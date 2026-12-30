//! The four motors from the title's request to the host's write.

use super::*;

fn asks(hub: &Hub, index: usize, levels: [f32; 4]) {
    set_rumble(&hub.devices[index], &levels);
}

fn plug(host: &Mutex<FakeHost>, slot: usize) {
    host.lock().unwrap().pads[slot] = Some(PadState { left_x: 0.5, ..Default::default() });
}

fn written(host: &Arc<Mutex<FakeHost>>) -> Vec<(usize, Motors)> {
    std::mem::take(&mut host.lock().unwrap().motors)
}

const FULL: Motors = Motors { low: u16::MAX, high: 0, left: u16::MAX, right: 32767 };

#[test]
fn the_trigger_motors_reach_the_host_and_a_pad_says_it_has_them() {
    let (hub, host) = fake();
    plug(&host, 0);
    hub.poll();
    assert_eq!(hub.devices[0].info.rumble_motors, rumble_motors(enginehook_pads::settings::trigger_motors()));
    assert_eq!((rumble_motors(true), rumble_motors(false)), (0xF, 0x3));
    asks(hub, 0, [1.0, 0.0, 1.0, 0.5]);
    hub.poll();
    assert_eq!(written(&host), [(0, FULL)]);
}

#[test]
fn a_request_that_changes_nothing_is_not_written_again() {
    let (hub, host) = fake();
    plug(&host, 0);
    hub.poll();
    hub.poll();
    assert_eq!(written(&host), [], "nothing asked, nothing written");
    asks(hub, 0, [1.0, 0.0, 1.0, 0.5]);
    hub.poll();
    asks(hub, 0, [1.0, 0.0, 1.0, 0.5]);
    hub.poll();
    hub.poll();
    assert_eq!(written(&host), [(0, FULL)]);
}

#[test]
fn the_motors_rest_while_the_game_is_paused_or_behind_and_run_again_after() {
    let (hub, host) = fake();
    plug(&host, 0);
    hub.poll();
    asks(hub, 0, [1.0, 0.0, 1.0, 0.5]);
    hub.poll();
    host.lock().unwrap().quiet = true;
    hub.poll();
    // The title goes on asking: nothing runs.
    asks(hub, 0, [1.0, 0.0, 1.0, 0.5]);
    hub.poll();
    assert_eq!(written(&host), [(0, FULL), (0, Motors::OFF)]);
    host.lock().unwrap().quiet = false;
    hub.poll();
    assert_eq!(written(&host), [(0, FULL)]);
}

#[test]
fn a_pad_that_comes_is_told_what_runs() {
    let (hub, host) = fake_with(true);
    plug(&host, 0);
    hub.poll();
    asks(hub, FALLBACK, [1.0, 0.0, 1.0, 0.5]);
    hub.poll();
    assert_eq!(written(&host), [(0, FULL)]);
    plug(&host, 1);
    hub.poll();
    hub.poll();
    assert_eq!(written(&host), [(0, FULL), (1, FULL)]);
}
