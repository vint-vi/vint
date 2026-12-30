//! The pictures taken with the phone in the game, as ordinary picture files.
//!
//! The title stores each one as a save of type 5 in a container of its own
//! (through the writer every save takes). Its data holds the JPEG the title
//! encoded: the length at 0x188 and the bytes from 0x18c. Those bytes are
//! written out as they are, to `photos` in the title's folder, once per
//! version of the container. The title's own copy is never touched.
//!
//! A picture goes when the player deletes the photo in the phone's gallery,
//! and only then: into the recycle bin, if it is
//! still the file written here. A photo the game drops by itself, a restore,
//! a new game or a container that is gone remove nothing.
//!
//! The work is done by a thread of its own, told by the store after a save is
//! on the disk, once when the game opens its saves, and by the seam that
//! knows a deletion is the player's; never on a thread of the title.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc::{Sender, channel};

use xxhash_rust::xxh3::xxh3_128;

use enginehook_contract::durable;

use crate::copies::stamp;
use crate::store;
use crate::title_rules::{self, DATA_BLOB, FILE_HEADER, HEADER_BLOB, TYPE_PHOTO};

/// The folder of the pictures, beside the title's saves.
pub const FOLDER: &str = "photos";
/// In it: which version of which container, saved when, became which file,
/// of how many bytes and of which hash.
const INDEX: &str = "exported.txt";
/// In a line of it, in place of a file: the save had no picture.
const NO_FILE: &str = "-";
const LENGTH_AT: usize = 0x188;
const PICTURE_AT: usize = 0x18c;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The length the save gives for its picture does not fit the save.
    Layout,
    /// The bytes there do not begin as a JPEG file does.
    NotJpeg,
}

impl Refused {
    pub fn name(self) -> &'static str {
        match self {
            Refused::Layout => "photo-layout",
            Refused::NotJpeg => "photo-not-jpeg",
        }
    }
}

/// The JPEG inside the data of a photo save.
pub fn picture(data: &[u8]) -> Result<&[u8], Refused> {
    let length = data.get(LENGTH_AT..PICTURE_AT).ok_or(Refused::Layout)?;
    let length = u32::from_le_bytes(length.try_into().expect("four bytes")) as usize;
    let bytes = PICTURE_AT.checked_add(length).and_then(|end| data.get(PICTURE_AT..end)).ok_or(Refused::Layout)?;
    if !bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Err(Refused::NotJpeg);
    }
    // Encoded into a buffer larger than the picture: the file ends at its end mark.
    let end = bytes.windows(2).rposition(|pair| pair == [0xff, 0xd9]).ok_or(Refused::NotJpeg)?;
    Ok(&bytes[..end + 2])
}

/// The size and the hash of a picture as the list writes them.
fn mark(bytes: &[u8]) -> (String, String) {
    (bytes.len().to_string(), format!("{:032x}", xxh3_128(bytes)))
}

/// Whether the list has this version of this container: a line of now
/// (`<container> v<N> t<time> <file> <bytes> <hash>`), one without the last
/// two, or one of the first form (`<container> v<N>`), which knew no time.
fn written_before(known: &str, name: &str, version: &str, time: &str) -> bool {
    known.lines().any(|line| {
        let mut fields = line.split(' ');
        fields.next() == Some(name) && fields.next() == Some(version) && fields.next().is_none_or(|t| t == time)
    })
}

/// A name in `folder` no picture has yet: a second one of the same second is `-2`.
fn free_name(folder: &Path, saved_at: u64) -> PathBuf {
    let base = format!("photo-{}", stamp(saved_at));
    let names = (1u32..).map(|n| if n == 1 { format!("{base}.jpg") } else { format!("{base}-{n}.jpg") });
    names.map(|name| folder.join(name)).find(|path| !path.exists()).expect("a free name")
}

/// The photo save the container `name` at `dir` holds now: its version, where
/// its data is, and the version and the time the list knows it by. The caller
/// holds the saves' lock.
fn photo_now(dir: &Path, name: &str) -> Option<(store::Version, usize, String, String)> {
    let version = store::current_named(dir, name).ok().flatten()?;
    let at = version.blobs.iter().position(|blob| blob == DATA_BLOB)?;
    // Only the head is read to know the kind: a story save is large.
    let mut head = [0u8; FILE_HEADER];
    let is_photo = std::fs::File::open(version.blob(at)).and_then(|mut file| std::io::Read::read_exact(&mut file, &mut head)).is_ok()
        && u32::from_le_bytes(head[8..12].try_into().expect("four bytes")) == TYPE_PHOTO;
    if !is_photo {
        return None;
    }
    // The title draws a photo's number at random and may use a name again
    // once its container is gone: the save's own time tells the two apart.
    let version_name = format!("v{}", version.highest);
    let time = format!("t{}", u64::from_le_bytes(head[0x20..0x28].try_into().expect("eight bytes")));
    Some((version, at, version_name, time))
}

/// Writes out every photo of the container folder `tree` that `folder` does
/// not have yet. Answers how many were written.
pub fn bring_out(tree: &Path, folder: &Path) -> std::io::Result<usize> {
    let index = folder.join(INDEX);
    let mut known = std::fs::read_to_string(&index).unwrap_or_default();
    let mut written = 0;
    let containers = {
        let _saves = store::saves_lock();
        store::containers(tree)
    };
    for (name, dir) in containers {
        let _saves = store::saves_lock();
        let Some((version, at, version_name, time)) = photo_now(&dir, &name) else {
            continue;
        };
        if written_before(&known, &name, &version_name, &time) {
            continue;
        }
        let data = std::fs::read(version.blob(at))?;
        let header = version.blobs.iter().position(|blob| blob == HEADER_BLOB).map(|i| std::fs::read(version.blob(i))).transpose()?;
        drop(_saves);
        let told = match title_rules::inspect(&name, header.as_deref().unwrap_or_default(), &data) {
            Ok(told) => told,
            Err(refused) => {
                tracing::warn!(save = %name, refusal = refused.name(), "photos: a photo save the title would not take is left out");
                continue;
            }
        };
        let mut file = None;
        match picture(&data) {
            Ok(jpeg) => {
                std::fs::create_dir_all(folder)?;
                let path = free_name(folder, told.saved_at);
                durable::replace(&path.with_extension("jpg.tmp"), &path, &[jpeg])?;
                let (bytes, hash) = mark(jpeg);
                file = path.file_name().map(|f| format!("{} {bytes} {hash}", f.to_string_lossy()));
                written += 1;
            }
            Err(refused) => tracing::warn!(save = %name, refusal = refused.name(), "photos: this photo save has no picture where the title puts it; left out"),
        }
        // Marked either way: a save without a picture is not tried at every save.
        known.push_str(&format!("{name} {version_name} {time} {}\n", file.as_deref().unwrap_or(NO_FILE)));
        std::fs::create_dir_all(folder)?;
        durable::save(&index, &known)?;
    }
    Ok(written)
}

/// What became of the picture of a photo the player deleted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Taken {
    /// This file went to the recycle bin.
    Binned(String),
    /// The photo was never written out, and now will not be.
    NeverWritten,
    /// The picture stays, and why.
    Stays(&'static str),
}

/// The name the title gives the container of a photo save.
pub fn container_name(number: u32, kind: u32) -> String {
    format!("GA{kind:03x}_{}", number as i32)
}

/// A file name this module gives, and nothing that leads elsewhere.
fn ours(file: &str) -> bool {
    file.starts_with("photo-") && file.ends_with(".jpg") && !file.contains(['/', '\\', ':'])
}

/// The player deleted the photo of the container `name` in the game: its
/// picture in `folder` goes to `bin`, if the list says which file it became
/// and that file is still as it was written. Only the line of the save the
/// container holds now is followed, and the title's container is not touched.
pub fn take_away(tree: &Path, folder: &Path, name: &str, bin: &dyn Fn(&Path) -> Result<(), String>) -> std::io::Result<Taken> {
    let found = {
        let _saves = store::saves_lock();
        let dir = store::containers(tree).into_iter().find(|(container, _)| container == name);
        dir.and_then(|(_, dir)| photo_now(&dir, name))
    };
    // Without the save the list's line cannot be told from an older photo of the same name.
    let Some((_, _, version, time)) = found else {
        return Ok(Taken::Stays("the title's save of the photo is not there to name its line of the list"));
    };
    let index = folder.join(INDEX);
    let known = std::fs::read_to_string(&index).unwrap_or_default();
    let key = format!("{name} {version} {time}");
    let line = known.lines().find(|line| line.strip_prefix(&key).is_some_and(|rest| rest.starts_with(' ')));
    let Some(line) = line else {
        if written_before(&known, name, &version, &time) {
            return Ok(Taken::Stays("the list is of before it named the files"));
        }
        // Deleted before the photo thread came to it: marked, so that it is not written out later.
        std::fs::create_dir_all(folder)?;
        durable::save(&index, format!("{known}{key} {NO_FILE}\n"))?;
        return Ok(Taken::NeverWritten);
    };
    let fields: Vec<&str> = line[key.len() + 1..].split(' ').collect();
    let (file, bytes, hash) = match fields[..] {
        [NO_FILE] => return Ok(Taken::Stays("no picture of it is here")),
        [file, bytes, hash] if ours(file) => (file, bytes, hash),
        [_] => return Ok(Taken::Stays("the list has no size and hash of the file: written by an earlier version")),
        _ => return Ok(Taken::Stays("the list's line is not one of ours")),
    };
    let path = folder.join(file);
    let Ok(now) = std::fs::read(&path) else {
        return Ok(Taken::Stays("the file is no longer there under its name"));
    };
    if mark(&now) != (bytes.to_owned(), hash.to_owned()) {
        return Ok(Taken::Stays("the file was changed since it was written"));
    }
    if let Err(refused) = bin(&path) {
        tracing::warn!(file, %refused, "photos: the recycle bin did not take the picture");
        return Ok(Taken::Stays("the recycle bin did not take it"));
    }
    let rest: String = known.lines().map(|other| if std::ptr::eq(other, line) { format!("{key} {NO_FILE}\n") } else { format!("{other}\n") }).collect();
    durable::save(&index, rest)?;
    Ok(Taken::Binned(file.to_owned()))
}

/// Moves `path` to the user's recycle bin with no window and no question; a
/// file the bin cannot take stays where it is.
///
/// The shell deletes for good, silently, what its bin cannot hold; a progress
/// sink that refuses such an item before the deletion stops that (the way of
/// Electron's `shell.trashItem`, `shell/common/platform_util_win.cc`).
#[cfg(windows)]
pub fn recycle(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use std::sync::atomic::{AtomicBool, Ordering};

    use windows::Win32::Foundation::{E_ABORT, RPC_E_CHANGED_MODE};
    use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance, CoInitializeEx, CoUninitialize};
    use windows::Win32::UI::Shell::{
        FOF_NO_UI, FOFX_EARLYFAILURE, FOFX_RECYCLEONDELETE, FileOperation, IFileOperation, IFileOperationProgressSink,
        IFileOperationProgressSink_Impl, IShellItem, SHCreateItemFromParsingName,
    };
    use windows_core::{HRESULT, PCWSTR, Ref, implement};

    /// The item goes to the bin, not away for good (`shobjidl_core.h`).
    const TSF_DELETE_RECYCLE_IF_POSSIBLE: u32 = 0x80;

    #[implement(IFileOperationProgressSink)]
    struct Sink {
        binned: std::sync::Arc<AtomicBool>,
    }

    #[allow(non_snake_case)]
    impl IFileOperationProgressSink_Impl for Sink_Impl {
        fn StartOperations(&self) -> windows_core::Result<()> {
            Ok(())
        }
        fn FinishOperations(&self, _: HRESULT) -> windows_core::Result<()> {
            Ok(())
        }
        fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows_core::Result<()> {
            Ok(())
        }
        fn PostRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> windows_core::Result<()> {
            Ok(())
        }
        fn PreMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> windows_core::Result<()> {
            Ok(())
        }
        fn PostMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> windows_core::Result<()> {
            Ok(())
        }
        fn PreCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> windows_core::Result<()> {
            Ok(())
        }
        fn PostCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> windows_core::Result<()> {
            Ok(())
        }
        fn PreDeleteItem(&self, flags: u32, _: Ref<IShellItem>) -> windows_core::Result<()> {
            if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE != 0 { Ok(()) } else { Err(E_ABORT.into()) }
        }
        fn PostDeleteItem(&self, _: u32, _: Ref<IShellItem>, deleted: HRESULT, in_bin: Ref<IShellItem>) -> windows_core::Result<()> {
            self.binned.store(deleted.is_ok() && !in_bin.is_null(), Ordering::Release);
            Ok(())
        }
        fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows_core::Result<()> {
            Ok(())
        }
        fn PostNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: &PCWSTR, _: u32, _: HRESULT, _: Ref<IShellItem>) -> windows_core::Result<()> {
            Ok(())
        }
        fn UpdateProgress(&self, _: u32, _: u32) -> windows_core::Result<()> {
            Ok(())
        }
        fn ResetTimer(&self) -> windows_core::Result<()> {
            Ok(())
        }
        fn PauseTimer(&self) -> windows_core::Result<()> {
            Ok(())
        }
        fn ResumeTimer(&self) -> windows_core::Result<()> {
            Ok(())
        }
    }

    let full = std::path::absolute(path).map_err(|e| e.to_string())?;
    let wide: Vec<u16> = full.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: the shell's file operation wants a single-threaded apartment,
    // and this thread is the photo thread's own or a caller's that has none
    // of another kind (then the answer is the refusal below).
    let apartment = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    if apartment == RPC_E_CHANGED_MODE {
        return Err("this thread cannot ask the shell".into());
    }
    let binned = std::sync::Arc::new(AtomicBool::new(false));
    let asked = (|| -> windows_core::Result<()> {
        // SAFETY: COM calls on this thread's apartment, with a path that ends
        // in a zero and objects that live until the end of the block.
        unsafe {
            let operation: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            operation.SetOperationFlags(FOF_NO_UI | FOFX_RECYCLEONDELETE | FOFX_EARLYFAILURE)?;
            let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None)?;
            let sink: IFileOperationProgressSink = Sink { binned: binned.clone() }.into();
            operation.DeleteItem(&item, &sink)?;
            operation.PerformOperations()
        }
    })();
    if apartment.is_ok() {
        // SAFETY: the pair of the initialisation above; every object of the block is released.
        unsafe { CoUninitialize() };
    }
    asked.map_err(|e| e.to_string())?;
    if binned.load(Ordering::Acquire) && !path.exists() { Ok(()) } else { Err("the shell did not put it in the bin".into()) }
}

/// No recycle bin is known here: the file stays.
#[cfg(not(windows))]
pub fn recycle(_: &Path) -> Result<(), String> {
    Err("no recycle bin on this system".into())
}

enum Work {
    /// The saves of this tree changed; its pictures go to this folder.
    Changed(PathBuf, PathBuf),
    /// The player deleted the photo of this container in the game.
    Deleted(String),
}

static QUEUE: OnceLock<Option<Sender<Work>>> = OnceLock::new();

fn queue() -> Option<&'static Sender<Work>> {
    let queue = QUEUE.get_or_init(|| {
        let (tx, rx) = channel::<Work>();
        let run = move || {
            let mut place = None;
            for work in rx {
                match work {
                    Work::Changed(tree, folder) => {
                        match bring_out(&tree, &folder) {
                            Ok(0) => {}
                            Ok(written) => tracing::info!(written, "photos: pictures written to the photos folder"),
                            Err(e) => tracing::warn!(%e, "photos: the photos folder could not be written; tried again at the next save"),
                        }
                        place = Some((tree, folder));
                    }
                    Work::Deleted(name) => {
                        let Some((tree, folder)) = &place else {
                            tracing::warn!(save = %name, "photos: a photo was deleted before the saves were opened; its picture stays");
                            continue;
                        };
                        match take_away(tree, folder, &name, &recycle) {
                            Ok(Taken::Binned(file)) => tracing::info!(save = %name, %file, "photos: deleted by the player in the game, the picture is in the recycle bin"),
                            Ok(Taken::NeverWritten) => tracing::info!(save = %name, "photos: deleted by the player before it was written out; no picture is made"),
                            Ok(Taken::Stays(why)) => tracing::info!(save = %name, why, "photos: deleted by the player in the game, the picture stays"),
                            Err(e) => tracing::warn!(save = %name, %e, "photos: the list of pictures could not be written; the picture stays"),
                        }
                    }
                }
            }
        };
        std::thread::Builder::new().name("photos".into()).spawn(run).ok().map(|_| tx)
    });
    queue.as_ref()
}

/// Tells the photo thread that the saves of `tree` changed. Returns at once.
pub fn changed(tree: &Path, folder: PathBuf) {
    if let Some(queue) = queue() {
        let _ = queue.send(Work::Changed(tree.to_owned(), folder));
    }
}

/// The player took the save `kind` of the photo `number` out of the phone's
/// gallery (seam `policy/photo-delete`, on a thread of the title's). Returns
/// at once; the photo thread does the rest.
pub fn player_deleted(number: u32, kind: u32) {
    if let Some(queue) = queue() {
        let _ = queue.send(Work::Deleted(container_name(number, kind)));
    }
}
