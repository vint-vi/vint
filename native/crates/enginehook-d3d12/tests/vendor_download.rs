//! The build's download of the vendored libraries (`build_vendor.rs`), against
//! a server on this machine.
#![cfg(windows)]

#[path = "../build_vendor.rs"]
#[allow(dead_code)]
mod build_vendor;

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::{Arc, Mutex};

use build_vendor::{File, LIBRARIES, Library, provide_with_policy, sha256, tool};

/// Exercise the downloader only against the private server started by `serve`.
/// Cargo's process-wide offline setting stays in force for real dependencies.
fn provide(library: &Library, vendor: &Path) -> Result<bool, String> {
    let port = library.url.strip_prefix("http://127.0.0.1:").and_then(|s| s.strip_suffix("/a.zip"));
    assert!(port.is_some_and(|s| s.parse::<u16>().is_ok()), "expected the loopback fixture");
    provide_with_policy(library, vendor, false)
}

/// What the server does with a request.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Whole,
    /// Closes the connection after 100 bytes.
    Cut,
    /// Knows no ranges: always sends all.
    NoRanges,
}

struct Server {
    url: &'static str,
    mode: Arc<Mutex<Mode>>,
    /// The first byte of each request.
    asked: Arc<Mutex<Vec<usize>>>,
}

fn serve(body: Vec<u8>) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/a.zip", listener.local_addr().unwrap()).leak();
    let (mode, asked) = (Arc::new(Mutex::new(Mode::Whole)), Arc::new(Mutex::new(Vec::new())));
    let server = Server { url, mode: mode.clone(), asked: asked.clone() };
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let lines = BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok).take_while(|line| !line.is_empty());
            let from = lines.filter_map(|line| line.to_lowercase().strip_prefix("range: bytes=")?.trim_end_matches('-').parse().ok()).last();
            let mode = *mode.lock().unwrap();
            asked.lock().unwrap().push(from.unwrap_or(0));
            let (status, range, part) = match from {
                Some(from) if mode != Mode::NoRanges => {
                    ("206 Partial Content", format!("Content-Range: bytes {from}-{}/{}\r\n", body.len() - 1, body.len()), &body[from..])
                }
                _ => ("200 OK", String::new(), &body[..]),
            };
            let sent = if mode == Mode::Cut { &part[..100] } else { part };
            let _ = write!(stream, "HTTP/1.1 {status}\r\n{range}Content-Length: {}\r\nConnection: close\r\n\r\n", part.len());
            let _ = stream.write_all(sent);
        }
    });
    server
}

/// A library of two files, its zip archive on a server.
fn library(tmp: &Path) -> (Library, Server) {
    let source = tmp.join("source");
    std::fs::create_dir_all(source.join("in/bin")).unwrap();
    // Not compressible, so that the archive is longer than a cut download.
    let bytes: Vec<u8> = (0u32..500).flat_map(|n| n.wrapping_mul(0x9E37_79B1).to_le_bytes()).collect();
    std::fs::write(source.join("in/bin/a.dll"), bytes).unwrap();
    std::fs::write(source.join("in/LICENSE.md"), "text").unwrap();
    let zipped = tool("tar").current_dir(&source).args(["-a", "-cf", "../a.zip", "in"]).status().unwrap();
    assert!(zipped.success());
    let hash = |path: &str| &*sha256(&tmp.join(path)).unwrap().leak();
    let files = vec![
        File { member: "in/bin/a.dll", path: "bin/a.dll", sha256: hash("source/in/bin/a.dll"), beside: None },
        File { member: "in/LICENSE*", path: "LICENSE.txt", sha256: hash("source/in/LICENSE.md"), beside: None },
    ];
    let server = serve(std::fs::read(tmp.join("a.zip")).unwrap());
    let library = Library { name: "One 1.0", licence: "a licence", url: server.url, sha256: hash("a.zip"), feature: None, folder: "one", files: files.leak() };
    (library, server)
}

#[test]
fn offline_requires_verified_files_before_any_request() {
    let tmp = tempfile::tempdir().unwrap();
    let (library, server) = library(tmp.path());
    let vendor = tmp.path().join("vendor");
    let error = provide_with_policy(&library, &vendor, true).unwrap_err();
    assert!(error.contains("offline build needs verified"), "{error}");
    assert!(server.asked.lock().unwrap().is_empty());
    assert!(!vendor.exists());
}

#[test]
fn downloads_once_and_leaves_nothing_else() {
    let tmp = tempfile::tempdir().unwrap();
    let (library, server) = library(tmp.path());
    let vendor = tmp.path().join("vendor 空 é");
    assert_eq!(provide(&library, &vendor), Ok(true));
    assert_eq!(std::fs::read_to_string(vendor.join("one/LICENSE.txt")).unwrap(), "text");
    assert!(!vendor.join("download/one").exists());
    assert_eq!(provide_with_policy(&library, &vendor, true), Ok(false), "present and right: no network");
    assert_eq!(server.asked.lock().unwrap().len(), 1);
    // A damaged file is not used.
    std::fs::write(vendor.join("one/bin/a.dll"), "damaged").unwrap();
    assert_eq!(provide(&library, &vendor), Ok(true));
    assert_eq!(sha256(&vendor.join("one/bin/a.dll")).unwrap(), library.files[0].sha256);
}

#[test]
fn a_wrong_hash_stops_and_keeps_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut library, _server) = library(tmp.path());
    let right = library.sha256;
    library.sha256 = "0000000000000000000000000000000000000000000000000000000000000000";
    let error = provide(&library, &tmp.path().join("vendor")).unwrap_err();
    assert!(error.contains("One 1.0") && error.contains("does not have the expected SHA-256") && error.contains("deleted"), "{error}");
    assert!(!tmp.path().join("vendor/one").exists() && !tmp.path().join("vendor/download/one/archive.zip").exists());
    // The archive is right and a file in it is not.
    library.sha256 = right;
    let [dll, licence] = library.files else { panic!("two files") };
    let bad = File { sha256: licence.sha256, ..*dll };
    library.files = vec![bad].leak();
    let error = provide(&library, &tmp.path().join("vendor")).unwrap_err();
    assert!(error.contains("not the file expected"), "{error}");
    assert!(!tmp.path().join("vendor/one").exists());
}

#[test]
fn an_interrupted_download_goes_on() {
    let tmp = tempfile::tempdir().unwrap();
    let (library, server) = library(tmp.path());
    let vendor = tmp.path().join("vendor");
    *server.mode.lock().unwrap() = Mode::Cut;
    let error = provide(&library, &vendor).unwrap_err();
    assert!(error.contains("build again: it goes on from there"), "{error}");
    assert!(!vendor.join("one").exists());
    *server.mode.lock().unwrap() = Mode::Whole;
    assert_eq!(provide(&library, &vendor), Ok(true));
    assert_eq!(*server.asked.lock().unwrap(), [0, 100]);
}

#[test]
fn a_server_without_ranges_starts_again() {
    let tmp = tempfile::tempdir().unwrap();
    let (library, server) = library(tmp.path());
    let vendor = tmp.path().join("vendor");
    *server.mode.lock().unwrap() = Mode::Cut;
    provide(&library, &vendor).unwrap_err();
    *server.mode.lock().unwrap() = Mode::NoRanges;
    assert_eq!(provide(&library, &vendor), Ok(true));
    assert_eq!(*server.asked.lock().unwrap(), [0, 100, 0]);
}

#[test]
fn two_builds_at_once_download_once() {
    let tmp = tempfile::tempdir().unwrap();
    let (library, server) = library(tmp.path());
    let vendor = tmp.path().join("vendor");
    let done: Vec<bool> = std::thread::scope(|scope| {
        let runs: Vec<_> = (0..4).map(|_| scope.spawn(|| provide(&library, &vendor).unwrap())).collect();
        runs.into_iter().map(|run| run.join().unwrap()).collect()
    });
    assert_eq!(done.iter().filter(|downloaded| **downloaded).count(), 1);
    assert_eq!(server.asked.lock().unwrap().len(), 1);
}

#[test]
fn the_list_is_https_with_whole_hashes_and_a_licence_for_each_library() {
    for library in LIBRARIES {
        assert!(library.url.starts_with("https://") && library.licence.contains("https://"), "{}", library.name);
        assert!(library.files.iter().any(|file| file.path.to_lowercase().contains("licen")), "{}", library.name);
        for hash in library.files.iter().map(|file| file.sha256).chain([library.sha256]) {
            assert!(hash.len() == 64 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')), "{hash}");
        }
    }
}
