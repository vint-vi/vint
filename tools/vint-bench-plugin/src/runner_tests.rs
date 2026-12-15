use super::*;
use std::sync::atomic::AtomicU64;

// Keep the clock deterministic even when the host spends a long time in
// a callback. The real host table and the process working folder stay out
// of this fixture.
static ELAPSED_MS: AtomicU64 = AtomicU64::new(0);

extern "C" fn log(_: u32, _: *const c_char) {}
extern "C" fn notify(_: *const c_char, _: *const c_char, _: *const c_char) {
    ELAPSED_MS.fetch_add(80, Ordering::Relaxed);
}
extern "C" fn teleport(_: f32, _: f32, _: f32) -> bool {
    false
}
extern "C" fn weather(_: i32, _: bool) -> bool {
    true
}
extern "C" fn set_time(_: i32, _: i32, _: i32) -> bool {
    true
}
extern "C" fn scale(_: f32) -> bool {
    true
}

static HOST: Api = Api {
    api_version: 2,
    struct_size: std::mem::size_of::<Api>() as u32,
    log,
    notify,
    game_base: 0,
    lookup_rva: 0,
    safe_read: 0,
    safe_write: 0,
    local_ped: 0,
    current_vehicle: 0,
    get_player_pos: 0,
    teleport_player: teleport,
    register_submenu: 0,
    add_action: 0,
    add_toggle: 0,
    add_slider: 0,
    register_child_submenu: 0,
    spawn_vehicle: 0,
    spawn_ped: 0,
    give_item: 0,
    equip_wardrobe_item: 0,
    set_weather: weather,
    set_time,
    set_time_scale: scale,
    draw_overlay_rect: 0,
    draw_overlay_text: 0,
};

#[test]
fn wait_then_finish_before_claiming_the_next_request() {
    let root =
        std::env::temp_dir().join(format!("vint-bench-{}-{}", std::process::id(), unix_ms()));
    fs::create_dir(&root).unwrap();
    let logs = Logs(&root);
    let (go, started, done) = (
        root.join("bench-go.txt"),
        root.join(STARTED),
        root.join(DONE),
    );
    let script = root.join("bench.ms");
    let request = format!("\u{feff}{}\r\nignored", script.display());
    let mut state = State::default();
    let epoch = Instant::now();
    let clock = || epoch + Duration::from_millis(ELAPSED_MS.load(Ordering::Relaxed));
    API.store(std::ptr::from_ref(&HOST).cast_mut(), Ordering::Release);
    fs::write(
        &script,
        "notify slow\ntp 1,2,3\nunsupported\nunsupported\nwait 100",
    )
    .unwrap();
    fs::write(&go, &request).unwrap();
    state.tick(&logs, clock);
    assert!(!go.exists() && started.is_file() && !done.exists());
    let log = fs::read_to_string(root.join("bench-plugin.log")).unwrap();
    assert!(log.contains("REFUSED"));
    assert_eq!(log.matches("skipped").count(), 1);

    fs::write(&go, &request).unwrap();
    ELAPSED_MS.store(179, Ordering::Relaxed);
    state.tick(&logs, clock);
    assert!(go.exists() && !done.exists());
    ELAPSED_MS.store(180, Ordering::Relaxed);
    state.tick(&logs, clock);
    assert!(go.exists() && fs::read_to_string(&done).unwrap().parse::<u128>().is_ok());
    ELAPSED_MS.store(249, Ordering::Relaxed);
    state.tick(&logs, clock);
    assert!(go.exists());
    ELAPSED_MS.store(250, Ordering::Relaxed);
    state.tick(&logs, clock);
    assert!(!go.exists() && !done.exists());
    API.store(std::ptr::null_mut(), Ordering::Release);
    state.cancel(&logs);
    assert!(state.run.is_none() && state.said_skips.is_empty());
    assert_eq!(fs::read_to_string(&done).unwrap(), "error cancelled");

    fs::write(&go, [0xff]).unwrap();
    assert!(logs.poll().is_none());
    assert!(!go.exists() && !started.exists());
    assert!(fs::read_to_string(&done).unwrap().starts_with("error "));
    fs::create_dir(started.with_extension("tmp")).unwrap();
    fs::write(&go, request).unwrap();
    assert!(logs.poll().is_none());
    assert!(fs::read_to_string(&done).unwrap().contains(STARTED));
    fs::remove_dir_all(&root).unwrap();
}
