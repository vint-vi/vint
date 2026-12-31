//! Our declarations against the vendored `dstorage.h` itself: interface ids,
//! base interfaces, method order and constants.

use std::mem::offset_of;

use windows::core::{IUnknown_Vtbl, Interface};

use super::*;

fn header() -> String {
    let path = std::path::Path::new(crate::storage::tests::DLL_DIR).join("../../include/dstorage.h");
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// What the header declares for an interface.
struct Declared {
    base: String,
    iid: String,
    methods: Vec<String>,
}

fn declared(header: &str, name: &str) -> Declared {
    header
        .split("DECLARE_INTERFACE_IID_(")
        .skip(1)
        .find_map(|rest| {
            let (head, rest) = rest.split_once(')')?;
            let mut head = head.split(',').map(|part| part.trim().trim_matches('"'));
            if head.next()? != name {
                return None;
            }
            let (base, iid) = (head.next()?.to_owned(), head.next()?.to_lowercase());
            let (body, _) = rest.split_once("\n};")?;
            let code: Vec<&str> = body.lines().filter(|line| !line.trim_start().starts_with("//")).collect();
            let code = code.join("\n");
            let methods = code.split("STDMETHODCALLTYPE ").skip(1);
            let methods = methods.map(|m| m.split('(').next().unwrap_or_default().to_owned()).collect();
            Some(Declared { base, iid, methods })
        })
        .unwrap_or_else(|| panic!("the header declares no {name}"))
}

/// The value of an enumerator or a `#define`.
fn value(header: &str, name: &str) -> i64 {
    header
        .lines()
        .find_map(|line| {
            let line = line.trim().trim_start_matches("#define ");
            let rest = line.strip_prefix(name)?;
            if !rest.starts_with([' ', '\t']) {
                return None;
            }
            let text = rest.trim_start_matches([' ', '\t', '=']).trim_end_matches(',');
            match text.strip_prefix("0x") {
                Some(hex) => i64::from_str_radix(hex, 16).ok(),
                None => text.parse().ok(),
            }
        })
        .unwrap_or_else(|| panic!("the header has no value for {name}"))
}

/// Checks an interface: its id, its base and each method at the slot the
/// header's order gives it, none missing.
macro_rules! check {
    ($header:expr, $interface:ident, $vtbl:ident, $base:literal, $base_vtbl:ident, [$($method:ident),* $(,)?]) => {{
        let name = stringify!($interface);
        let there = declared($header, name);
        assert_eq!(there.iid, format!("{:?}", $interface::IID).to_lowercase(), "{name}: id");
        assert_eq!(there.base, $base, "{name}: base");
        let ours = [$((stringify!($method), offset_of!($vtbl, $method))),*];
        let slots = (0..there.methods.len()).map(|i| size_of::<$base_vtbl>() + i * size_of::<usize>());
        let expected: Vec<(&str, usize)> = there.methods.iter().map(String::as_str).zip(slots).collect();
        assert_eq!(ours.as_slice(), expected, "{name}: methods and slots");
        assert_eq!(size_of::<$vtbl>(), size_of::<$base_vtbl>() + ours.len() * size_of::<usize>(), "{name}: nothing after them");
    }};
}

#[test]
fn every_interface_has_the_headers_id_base_and_method_order() {
    let h = &header();
    check!(
        h, IDStorageFactory, IDStorageFactory_Vtbl, "IUnknown", IUnknown_Vtbl,
        [CreateQueue, OpenFile, CreateStatusArray, SetDebugFlags, SetStagingBufferSize]
    );
    // VINT, 2026-12-30. Check the factory's custom queue against this SDK.
    check!(h, IDStorageCustomDecompressionQueue, IDStorageCustomDecompressionQueue_Vtbl, "IUnknown", IUnknown_Vtbl, [GetEvent, GetRequests, SetRequestResults]);
    check!(h, IDStorageFactory1, IDStorageFactory1_Vtbl, "IDStorageFactory", IDStorageFactory_Vtbl, [CreateQueue1]);
    check!(h, IDStorageFile, IDStorageFile_Vtbl, "IUnknown", IUnknown_Vtbl, [Close, GetFileInformation]);
    check!(h, IDStorageStatusArray, IDStorageStatusArray_Vtbl, "IUnknown", IUnknown_Vtbl, [IsComplete, GetHResult]);
    check!(
        h, IDStorageQueue, IDStorageQueue_Vtbl, "IUnknown", IUnknown_Vtbl,
        [EnqueueRequest, EnqueueStatus, EnqueueSignal, Submit, CancelRequestsWithTag, Close, GetErrorEvent, RetrieveErrorRecord, Query]
    );
    check!(h, IDStorageQueue1, IDStorageQueue1_Vtbl, "IDStorageQueue", IDStorageQueue_Vtbl, [EnqueueSetEvent]);
    check!(h, IDStorageQueue2, IDStorageQueue2_Vtbl, "IDStorageQueue1", IDStorageQueue1_Vtbl, [GetCompressionSupport]);
}

#[test]
fn every_constant_is_the_headers() {
    let h = &header();
    for (name, ours) in [
        ("DSTORAGE_SDK_VERSION", 400),
        ("DSTORAGE_REQUEST_SOURCE_FILE", SOURCE_FILE as i64),
        ("DSTORAGE_REQUEST_SOURCE_MEMORY", SOURCE_MEMORY as i64),
        ("DSTORAGE_PRIORITY_NORMAL", i64::from(PRIORITY_NORMAL)),
        ("DSTORAGE_MIN_QUEUE_CAPACITY", i64::from(MIN_CAPACITY)),
        ("DSTORAGE_MAX_QUEUE_CAPACITY", i64::from(MAX_CAPACITY)),
        ("DSTORAGE_COMPRESSION_FORMAT_GDEFLATE", FORMAT_GDEFLATE as i64),
        ("DSTORAGE_COMPRESSION_FORMAT_NONE", FORMAT_NONE as i64),
        ("DSTORAGE_CUSTOM_COMPRESSION_0", FORMAT_ZLIB as i64),
        ("DSTORAGE_CUSTOM_DECOMPRESSION_FLAG_DEST_IN_UPLOAD_HEAP", i64::from(DEST_IN_UPLOAD_HEAP)),
        ("DSTORAGE_COMMAND_TYPE_REQUEST", i64::from(COMMAND_REQUEST)),
        ("DSTORAGE_REQUEST_DESTINATION_BUFFER", DESTINATION_BUFFER as i64),
        ("DSTORAGE_REQUEST_DESTINATION_MULTIPLE_SUBRESOURCES_RANGE", DESTINATION_SUBRESOURCES_RANGE as i64),
    ] {
        assert_eq!(value(h, name), ours, "{name}");
    }
    for (name, ours) in crate::storage::support::FLAGS {
        assert_eq!(value(h, name), i64::from(ours), "{name}");
    }
}
