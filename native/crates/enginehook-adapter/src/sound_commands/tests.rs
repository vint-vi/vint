use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::atomic::AtomicU32;

use enginehook_seam::sitetable::{Field, SiteEntry, SiteTable};
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
};

use super::install::{Form, Row, collect_stub, decode, plan};
use super::ring::{BYTES, Walk};
use super::*;

const ROWS: &str = include_str!("../../sites/sound-commands.toml");
const MIXER: usize = 0x5A5A;

// The title's side of the client, kept by the fakes below.
#[derive(Default)]
struct Title {
    /// Commands of each slot, by the slot's address.
    commands: Vec<(usize, Vec<usize>)>,
    /// Commands run, in order.
    run: Vec<usize>,
    /// Free marks of each semaphore, by handle (index + 1).
    semaphores: Vec<i32>,
    closed: Vec<usize>,
    freed: Vec<usize>,
    no_memory: bool,
}

thread_local!(static TITLE: RefCell<Title> = RefCell::default());

fn title<R>(with: impl FnOnce(&mut Title) -> R) -> R {
    TITLE.with(|title| with(&mut title.borrow_mut()))
}

fn put<T>(at: usize, value: T) {
    // SAFETY: inside a test's client.
    unsafe { (at as *mut T).write_unaligned(value) }
}

fn get<T: Copy>(at: usize) -> T {
    // SAFETY: inside a test's client.
    unsafe { (at as *const T).read_unaligned() }
}

extern "system" fn create(_: u32, _: u32) -> u32 {
    unreachable!()
}
extern "system" fn slot_init(slot: usize) -> usize {
    put(slot, [0u8; 0x24]);
    slot
}
extern "system" fn buffers_init(records: usize) -> usize {
    for record in [records, records + 0x38] {
        put(record, [0u8; 0x38]);
        let handle = title(|title| {
            title.semaphores.push(1);
            title.semaphores.len()
        });
        put(record, handle);
    }
    records
}
extern "system" fn slot_fill(slot: usize, bytes: u32, record: usize, id: u32) -> usize {
    put(slot, record);
    put(slot + 0x08, if title(|title| title.no_memory) { 0 } else { slot });
    put(slot + 0x10, bytes);
    put(slot + 0x14, 1u8);
    put(slot + 0x20, id);
    slot
}
extern "system" fn slot_free(slot: usize) -> usize {
    title(|title| title.freed.push(slot));
    slot
}
extern "system" fn close_handle(handle: usize) -> i32 {
    title(|title| title.closed.push(handle));
    1
}
extern "system" fn walk_begin(walk: *mut Walk, slot: usize) -> usize {
    // SAFETY: the walk of the code under test.
    unsafe { *walk = Walk { slot, ..Walk::default() } };
    walk as usize
}
extern "system" fn walk_next(walk: *mut Walk) -> usize {
    // SAFETY: as above.
    let walk = unsafe { &mut *walk };
    walk.at += 1;
    title(|title| {
        let commands = title.commands.iter().find(|(slot, _)| *slot == walk.slot);
        commands.and_then(|(_, commands)| commands.get(walk.at as usize - 1)).copied().unwrap_or(0)
    })
}
extern "system" fn run(mixer: usize, command: usize) -> usize {
    assert_eq!(mixer, MIXER);
    title(|title| title.run.push(command));
    0
}
extern "system" fn walk_end(slot: usize, kept: u32) {
    assert_eq!(kept, 0);
    title(|title| title.commands.retain(|(of, _)| *of != slot));
}
extern "system" fn release(semaphore: usize, count: i32) -> i32 {
    title(|title| title.semaphores[semaphore - 1] += count);
    1
}

fn fakes() -> Calls {
    Calls {
        clients: 0,
        block_count: 0x1548,
        delay: 3,
        create,
        slot_init,
        buffers_init,
        slot_fill,
        slot_free,
        close_handle,
        walk_begin,
        walk_next,
        run,
        walk_end,
        release,
    }
}

/// A client as the title makes it, widened; and the update that uses it.
struct Model {
    memory: Box<[u64; BYTES as usize / 8]>,
    calls: Calls,
}

impl Model {
    fn new() -> Model {
        TITLE.with(|title| title.take());
        // What an allocator hands out: not zero.
        let mut model = Model { memory: Box::new([0xCDCD_CDCD_CDCD_CDCD; BYTES as usize / 8]), calls: fakes() };
        let at = model.memory.as_mut_ptr() as usize;
        slot_init(at);
        slot_init(at + 0x28);
        buffers_init(at + 0x50);
        slot_fill(at, 64, at + 0x50, 9);
        slot_fill(at + 0x28, 64, at + 0x88, 9);
        for (field, value) in [(0xC0, 9u32), (0xC4, 0), (0xC8, 1), (0xCC, 0), (0xD0, 0)] {
            put(at + field, value);
        }
        // SAFETY: a client of the size and shape the title makes.
        unsafe { model.client().widen(9, 64, &model.calls) }.unwrap();
        model
    }

    fn client(&self) -> Client {
        Client(self.memory.as_ptr() as usize)
    }

    fn slot(&self) -> usize {
        self.client().slot(get(self.client().0 + 0xC8))
    }

    fn semaphore(&self, slot: usize) -> usize {
        get(get::<usize>(slot))
    }

    /// Whether the update's wait on its current buffer passes; takes it.
    fn wait(&self) -> bool {
        let semaphore = self.semaphore(self.slot());
        title(|title| {
            let free = title.semaphores[semaphore - 1] > 0;
            title.semaphores[semaphore - 1] -= i32::from(free);
            free
        })
    }

    /// One update: `commands` into the current slot, then the hand-over.
    fn give(&self, noted: u32, commands: &[usize]) {
        title(|title| title.commands.push((self.slot(), commands.to_vec())));
        // SAFETY: the model's client.
        unsafe { self.client().hand_over(noted) }.unwrap();
    }

    fn collect(&self, blocks: u32) -> Vec<usize> {
        // SAFETY: the model's client.
        unsafe { self.client().collect(MIXER, blocks, &self.calls) };
        title(|title| std::mem::take(&mut title.run))
    }
}

#[test]
fn the_added_slots_lie_behind_the_title_and_do_not_overlap() {
    let model = Model::new();
    let at = model.client().0;
    let mut spans: Vec<(usize, usize)> = ring::RING.iter().map(|index| (model.client().slot(*index) - at, 0x28)).collect();
    spans.extend(ring::RING.iter().map(|index| (get::<usize>(model.client().slot(*index)) - at, 0x38)));
    spans.push((0xC0, 0x18));
    spans.sort_unstable();
    assert_eq!(spans[0].0, 0);
    assert!(spans.windows(2).all(|pair| pair[0].0 + pair[0].1 <= pair[1].0), "{spans:x?}");
    let (last, bytes) = spans[spans.len() - 1];
    assert_eq!(last + bytes, BYTES as usize);
}

#[test]
fn buffers_are_taken_in_the_order_of_the_hand_over_three_blocks_late() {
    let model = Model::new();
    // The title starts at index 1; four turns, one block apart.
    let mut used = Vec::new();
    for turn in 0..4u32 {
        assert!(model.wait(), "turn {turn}");
        used.push(model.slot());
        model.give(10 + turn, &[turn as usize * 2 + 1, turn as usize * 2 + 2]);
    }
    let slots = [1, 6, 7, 0].map(|index| model.client().slot(index));
    assert_eq!(used, slots);
    assert_eq!(model.collect(12), [], "two blocks after the first");
    assert_eq!(model.collect(13), [1, 2]);
    assert_eq!(get::<u32>(model.client().0 + 0xD0), 0);
    assert_eq!(model.collect(15), [3, 4, 5, 6], "two at once, in order");
    assert_eq!(get::<u32>(model.client().0 + 0xD0), 2);
    assert_eq!(model.collect(16), [7, 8]);
    assert_eq!(model.collect(99), []);
}

#[test]
fn the_fifth_turn_waits_until_the_mixer_frees_the_first_buffer() {
    let model = Model::new();
    for turn in 0..4 {
        assert!(model.wait());
        model.give(turn, &[turn as usize + 1]);
    }
    assert!(!model.wait(), "all four in use");
    assert_eq!(model.collect(2), []);
    assert!(!model.wait(), "nothing is freed early");
    assert_eq!(model.collect(3), [1]);
    assert!(model.wait());
    model.give(4, &[5]);
    assert!(!model.wait());
    assert_eq!(model.collect(50), [2, 3, 4, 5]);
    // Every semaphore is back to one, never more.
    assert!(model.wait());
    model.give(50, &[]);
    model.collect(53);
    assert_eq!(title(|title| title.semaphores.clone()), [1; 4]);
}

#[test]
fn many_turns_of_uneven_length_lose_double_or_swap_nothing() {
    let model = Model::new();
    let (mut blocks, mut given, mut taken, mut seed) = (0u32, 0usize, Vec::new(), 7u32);
    while given < 5000 {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        if seed >> 30 == 0 {
            blocks += 1;
            taken.extend(model.collect(blocks));
        } else if model.wait() {
            given += 1;
            model.give(blocks, &[given]);
        }
    }
    taken.extend(model.collect(blocks + 3));
    assert_eq!(taken, (1..=5000).collect::<Vec<_>>());
}

#[test]
fn the_update_and_the_mixer_on_two_threads_keep_the_order() {
    let model = Model::new();
    let client = model.client();
    let blocks = AtomicU32::new(0);
    let taken = AtomicU32::new(0);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            // This thread has its own fakes: the commands are the numbers.
            let calls = fakes();
            title(|title| title.semaphores = vec![0; 4]);
            let mut last = 0;
            while taken.load(Ordering::Acquire) < 20_000 {
                let now = blocks.fetch_add(1, Ordering::Relaxed);
                // SAFETY: the model's client, whose owner waits below.
                unsafe { client.collect(MIXER, now, &calls) };
                let freed: i32 = title(|title| std::mem::take(&mut title.semaphores).iter().sum());
                title(|title| title.semaphores = vec![0; 4]);
                if freed > 0 {
                    let number = get::<u32>(client.0 + 0xD0) + 1;
                    assert_eq!(number, last + freed as u32, "one after the other");
                    last = number;
                    taken.store(number, Ordering::Release);
                }
            }
        });
        for turn in 0..20_000u32 {
            while turn - taken.load(Ordering::Acquire) >= 4 {
                std::hint::spin_loop();
            }
            // SAFETY: the current slot is free: fewer than four are out.
            unsafe { client.hand_over(blocks.load(Ordering::Relaxed)) }.unwrap();
        }
    });
}

#[test]
fn a_shutdown_with_buffers_in_flight_frees_the_added_two_once() {
    let model = Model::new();
    for turn in 0..3 {
        assert!(model.wait());
        model.give(turn, &[1]);
    }
    // SAFETY: the model's client, not used again.
    unsafe { model.client().close(&model.calls) };
    title(|title| {
        // The title's own two are handles 1 and 2 and slots 0 and 1.
        title.closed.sort_unstable();
        title.freed.sort_unstable();
        assert_eq!(title.closed, [3, 4]);
        assert_eq!(title.freed, [6, 7].map(|index| model.client().slot(index)));
        assert!(title.run.is_empty(), "nothing runs at the shutdown");
    });
}

#[test]
fn a_missing_buffer_and_a_foreign_index_are_named() {
    let model = Model::new();
    title(|title| title.no_memory = true);
    // SAFETY: the model's client.
    let refusal = unsafe { model.client().widen(9, 64, &model.calls) }.unwrap_err();
    assert_eq!(refusal.name(), "sound-commands-buffer");
    put(model.client().0 + 0xC8, 2i32);
    // SAFETY: the model's client; index 2 is refused before it is used.
    assert_eq!(unsafe { model.client().hand_over(1) }, Err(2));
    assert_eq!(get::<u32>(model.client().0 + 0xCC), 0, "nothing written");
}

static SEEN: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

extern "system" fn seen(mixer: usize, client: usize) {
    SEEN[0].store(mixer, Ordering::Relaxed);
    SEEN[1].store(client, Ordering::Relaxed);
}

/// Runs the real stub between two landing places, as the mixer's loop does.
#[test]
fn the_loop_stub_takes_the_game_client_and_leaves_the_others_to_the_title() {
    // SAFETY: a fresh page, freed at the end.
    let page = unsafe { VirtualAlloc(std::ptr::null(), 0x1000, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE) } as usize;
    assert_ne!(page, 0);
    let game = AtomicUsize::new(0x7777);
    // push rsi; push r14; sub rsp, 28h; mov rsi, rcx; mov r14, rdx
    let mut code = vec![0x56, 0x41, 0x56, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xCE, 0x49, 0x89, 0xD6];
    let length = collect_stub(0, 0, 0, 0).len();
    let (back, next) = (page + code.len() + length, page + code.len() + length + 7);
    code.extend(collect_stub(game.as_ptr() as usize, seen as *const () as usize, back, next));
    // back: lea rax, [rax+rcx+1]; jmp done; next: mov eax, 2; done:
    code.extend([0x48, 0x8D, 0x44, 0x08, 0x01, 0xEB, 0x05, 0xB8, 2, 0, 0, 0]);
    // add rsp, 28h; pop r14; pop rsi; ret
    code.extend([0x48, 0x83, 0xC4, 0x28, 0x41, 0x5E, 0x5E, 0xC3]);
    // SAFETY: the page is writable and executable and holds the code above.
    let pass = unsafe {
        std::ptr::copy_nonoverlapping(code.as_ptr(), page as *mut u8, code.len());
        std::mem::transmute::<usize, extern "system" fn(usize, *const usize) -> usize>(page)
    };
    let (other, ours) = (0x1234_5678_9ABCusize, 0x7777usize);
    assert_eq!(pass(MIXER, &other), other + 1, "rax is the client and ecx 0, as the title's two instructions leave them");
    assert_eq!(SEEN[1].load(Ordering::Relaxed), 0);
    assert_eq!(pass(MIXER, &ours), 2);
    assert_eq!([SEEN[0].load(Ordering::Relaxed), SEEN[1].load(Ordering::Relaxed)], [MIXER, ours]);
    // SAFETY: the page made above.
    unsafe { VirtualFree(page as *mut c_void, 0, MEM_RELEASE) };
}

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

fn row(table: &SiteTable, name: &str) -> SiteEntry {
    table.sites.iter().find(|row| row.name == name).expect("the row").clone()
}

/// A mapped image that holds the rows' bytes and nothing else.
struct FakeImage(usize);

impl FakeImage {
    fn new(table: &SiteTable) -> FakeImage {
        let end = table.sites.iter().map(|row| row.rva.unwrap() as usize + 0x1000).max().unwrap();
        // SAFETY: a fresh read-write allocation.
        let base = unsafe { VirtualAlloc(std::ptr::null(), end, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        let image = FakeImage(base);
        for row in &table.sites {
            image.at(row).copy_from_slice(&row.bytes);
        }
        image
    }

    #[allow(clippy::mut_from_ref)]
    fn at(&self, row: &SiteEntry) -> &mut [u8] {
        // SAFETY: inside the allocation; one borrow at a time in these tests.
        unsafe { std::slice::from_raw_parts_mut((self.0 + row.rva.unwrap() as usize) as *mut u8, row.bytes.len()) }
    }

    fn changed(&self, table: &SiteTable) -> Vec<String> {
        table.sites.iter().filter(|row| self.at(row) != &row.bytes[..]).map(|row| row.name.clone()).collect()
    }
}

impl Drop for FakeImage {
    fn drop(&mut self) {
        // SAFETY: the allocation made in `new`.
        unsafe { VirtualFree(self.0 as *mut c_void, 0, MEM_RELEASE) };
    }
}

#[test]
fn another_image_or_other_bytes_are_refused_unwritten_then_the_rows_go_in() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    let image = FakeImage::new(&table);
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    assert_eq!(install_table(&table, image.0, &other).unwrap_err().name(), "sound-commands-image-mismatch");
    // A row that is only compared counts too.
    let compared = row(&table, "hand_over_as_it_was");
    image.at(&compared)[3] ^= 1;
    assert_eq!(install_table(&table, image.0, &table.image).unwrap_err().name(), "sound-commands-site-bytes");
    image.at(&compared)[3] ^= 1;
    assert!(image.changed(&table).is_empty());

    install_table(&table, image.0, &table.image).expect("installed");
    assert_eq!(image.changed(&table), ["client_size", "client_create", "client_collect", "client_hand_over", "client_free"]);
    assert_eq!(image.at(&row(&table, "client_size")), [0xB9, 0xB0, 0x01, 0, 0]);
    assert_eq!(image.at(&row(&table, "client_collect"))[0], 0xE9);
    assert_eq!(calls().clients, image.0 + 0x9AE_9950);
    assert_eq!((calls().block_count, calls().delay), (0x1548, 3));
}

#[test]
fn a_row_that_disagrees_with_its_bytes_is_refused() {
    let table = table();
    for (name, key) in [
        ("client_size", "title_bytes"),
        ("client_size", "bytes_to"),
        ("client_create", "target_rva"),
        ("client_free", "target_rva"),
        ("block_count", "offset"),
        ("block_delay", "blocks"),
        ("clients", "target_rva"),
        ("run", "operand"),
    ] {
        let mut changed = row(&table, name);
        changed.fields.insert(key.to_owned(), Field::Int(0x10));
        assert_eq!(decode(&changed).unwrap_err().name(), "sound-commands-site-row", "{name} {key}");
    }
}

#[test]
fn a_plan_needs_every_row_once() {
    let table = table();
    let rows: Vec<Row<'_>> = table.sites.iter().map(|row| decode(row).unwrap()).collect();
    assert!(plan(&rows).is_ok());
    for at in 0..rows.len() {
        let mut fewer = rows.clone();
        let gone = fewer.remove(at);
        assert_eq!(plan(&fewer).unwrap_err().name(), "sound-commands-site-row", "{}", gone.name);
        fewer.push(rows[(at + 1) % rows.len()]);
        assert!(plan(&fewer).is_err(), "{} twice", gone.name);
    }
    assert_eq!(rows.iter().filter(|row| row.form.writes()).count(), 5);
    assert_eq!(rows.iter().filter(|row| row.form == Form::Same).count(), 2);
}

#[test]
fn an_empty_image_fails_the_audit_at_every_row() {
    let table = table();
    let audit = audit(&[], &table.image);
    assert!(audit.whole.is_ok());
    assert_eq!(audit.rows.len(), table.sites.len());
    assert!(audit.rows.iter().all(|row| row.verdict.is_err()));
}
