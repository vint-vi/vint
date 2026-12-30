use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use super::*;

/// The words `PIXEventsLegacy.h` writes for an event without arguments and an
/// ANSI text, worked out by hand from its shifts and masks.
#[test]
fn a_name_is_the_published_blob() {
    let name = Name::event("dl_hud", colour(1, 2, 3));
    let text = u64::from_le_bytes(*b"dl_hud\0\0");
    assert_eq!(name.words[..4], [0x800, 0xff01_0203, 0x0440_0000_0000_0000, text]);
    assert_eq!(name.bytes, 32);
    assert_eq!(Name::point("x", 0).words[0], 0x2000);
    // Eight letters fill a word, and the text still ends inside the blob.
    let full = Name::event("dl_radar", 0);
    assert_eq!((full.bytes, full.words[4], full.text().as_str()), (40, 0, "dl_radar"));
    let longest = "a".repeat(TEXT);
    let name = Name::event(&longest, 0);
    assert_eq!((name.bytes as usize, name.text()), (size_of_val(&name.words), longest));
    assert_eq!(Name::numbered("pass 0x", 0x0f16_e0fc, 0).text(), "pass 0x0f16e0fc");
}

/// As vkd3d-proton reads it (`decode_pix_blob`): the type from bits 10 to 19,
/// 1 or 2 and for a marker 7 or 8; the text at byte 24, `size - 24` long at
/// most, ANSI by bit 54 of the word before it.
#[test]
fn the_layer_on_linux_reads_the_name() {
    for (name, kinds) in [(Name::event("temporalaa", TITLE), [1, 2]), (Name::point("temporalaa", OWN), [7, 8])] {
        let kind = (name.words[0] & 0x000F_FC00) >> 10;
        assert!(kinds.contains(&kind), "{kind}");
        assert_ne!(name.words[2] & 0x0040_0000_0000_0000, 0);
        let bytes: Vec<u8> = name.words.iter().flat_map(|w| w.to_le_bytes()).take(name.bytes as usize).skip(24).collect();
        assert!(bytes.starts_with(b"temporalaa\0"));
    }
}

#[test]
fn what_has_no_name_goes_by_its_number() {
    assert_eq!(title::pass(0x7d71_34f2).text(), "dl_gbuf_visible");
    assert_eq!(title::pass(0x944f_a9d9).text(), "hud");
    assert_eq!(title::pass(1).text(), "pass 0x00000001");
    assert_eq!(title::draw_list(67).text(), "dl_gbuf_visible");
    assert_eq!(title::draw_list(58).text(), "draw list 0x0000003a");
    assert_eq!(title::draw_list(0).text(), "title, in no draw list");
}

/// On the runtime the product ships: nothing is touched unless asked, and
/// asked the lists made from then on hand their events to the driver.
#[test]
fn the_device_hands_events_to_the_driver_only_when_asked() {
    let device = enginehook_contract::test_card::warp().shipped(env!("AGILITY_TEST_DIR")).device();
    let tools: IDeviceTools2 = device.cast().expect("the shipped runtime has ID3D12DeviceTools2");
    // SAFETY: a live interface.
    let mode = || unsafe { tools.annotation_mode() };
    assert_eq!((settle(&device, false), mode()), (None, 0));
    assert!(settle(&device, true).is_some());
    assert_eq!(mode(), DRIVER_RETAIL);
    assert!(settle(&device, false).is_some(), "a device in that mode asks by itself");
}

/// Our own work: the event closes at the scope's end, on an early return too,
/// and the event of an upload batch lasts from its list's reset to its close.
#[test]
fn our_own_work_is_named_and_closed_before_its_list() {
    use crate::resource::upload::{Class, Engine, UploadList};
    let device = crate::texture::gpu_detile::tests::warp_device();
    let uploader = crate::resource::tests::bound_uploader(&device);
    let cut_short = |list: &UploadList<'_>, early: bool| {
        let _event = own::scope(list.raw(), &own::DETILE);
        if early {
            return 0;
        }
        1
    };
    let batch = || {
        seen::take();
        for engine in [Engine::Direct, Engine::Copy] {
            uploader
                .record(uploader.lease(Class::Visible).on(engine), |list| {
                    assert_eq!(cut_short(list, true) + cut_short(list, false), 1);
                    Ok(None)
                })
                .unwrap();
        }
        uploader.flush().unwrap();
        let mut lists: Vec<(usize, Vec<seen::Call>)> = Vec::new();
        for (list, call) in seen::take() {
            match lists.iter_mut().find(|(id, _)| *id == list) {
                Some((_, calls)) => calls.push(call),
                None => lists.push((list, vec![call])),
            }
        }
        lists.iter().map(|(_, calls)| seen::nested(calls)).collect::<Vec<_>>()
    };
    seen::force(true);
    let detile = "EngineHook: texture detile()";
    let named = batch();
    assert_eq!(named.len(), 2, "{named:?}");
    assert_eq!(named[0], format!("EngineHook: uploads, direct queue({detile}{detile})"));
    // The copy role may run on a direct queue: then its lists are direct ones.
    assert!(named[1].ends_with(&format!(" queue({detile}{detile})")), "{named:?}");
    seen::force(false);
    assert_eq!(batch(), Vec::<String>::new());
}

/// What one event costs the recording thread in D3D12 itself, without and with
/// the driver's copy. WARP's driver only counts the call: a card's own cost
/// comes on top.
#[test]
#[ignore = "a measurement: run alone, --nocapture"]
fn the_cost_of_an_event() {
    const PAIRS: u32 = 20_000;
    for to_driver in [false, true] {
        let device = enginehook_contract::test_card::warp().shipped(env!("AGILITY_TEST_DIR")).device();
        if to_driver {
            println!("driver takes them: {:?}", settle(&device, true));
        }
        // SAFETY: plain creations and recordings on live objects of this test.
        unsafe {
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
            let name = title::pass(0x7d71_34f2);
            let mut best = f64::MAX;
            for _ in 0..7 {
                let started = std::time::Instant::now();
                for _ in 0..PAIRS {
                    list.BeginEvent(PIX3_BLOB, name.data(), name.bytes);
                    list.EndEvent();
                }
                best = best.min(started.elapsed().as_nanos() as f64 / f64::from(PAIRS));
                list.Close().unwrap();
                allocator.Reset().unwrap();
                list.Reset(&allocator, None).unwrap();
            }
            list.Close().unwrap();
            println!("to_driver={to_driver}: {best:.0} ns for a begin and its end");
        }
    }
}
