// VINT, 2026-12-30. Ported from VINT's first renderer.
//! Read the title viewport on the thread recording the FSR dispatch.
//! The offsets below apply only to BUILD. See the viewports table at 934ba8c in crates/vint-game/src/hooks.rs.
use std::sync::OnceLock;

use enginehook_d3d12::framegen::{self, Camera};
use enginehook_seam::title_tls;

const BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
const INDEX: [usize; 2] = [0xA21_0D10, 0xA21_0D14];
const TABLE: usize = 0xA94_BBB0;
const STRIDE: usize = 0x730;
static BASE: OnceLock<usize> = OnceLock::new();

pub(crate) fn install(base: usize, hash: &str) -> bool {
    if base == 0 || !BUILD.eq_ignore_ascii_case(hash) || BASE.set(base).is_err() {
        return false;
    }
    framegen::set_camera_source(read);
    true
}

fn record(index: i32) -> Option<usize> {
    (0..16).contains(&index).then(|| TABLE + index as usize * STRIDE)
}

fn read() -> Option<Camera> {
    let base = *BASE.get()?;
    let tls = title_tls::block();
    if tls == 0 {
        return None;
    }
    // SAFETY: the host verified the mapped build before installing this
    // callback. The current recording thread owns its TLS and selected view.
    // Read only the two index slots and the bounded record, exactly as
    // pass_postfx_chain_q does. All fields are naturally aligned.
    unsafe {
        let flags = ((tls + 0x12D8) as *const u32).read_volatile();
        let slot = INDEX[usize::from(flags & 0x26 != 0)];
        let index = ((base + slot) as *const i32).read_volatile();
        let viewport = base + record(index)?;
        let matrix = ((viewport + 0xC0) as *const [[f32; 4]; 4]).read_volatile();
        let [near, far, fov_degrees, aspect] = ((viewport + 0x6D0) as *const [f32; 4]).read_volatile();
        if !matrix.iter().flatten().all(|v| v.is_finite()) ||
            ![near, far, fov_degrees, aspect].iter().all(|v| v.is_finite() && *v > 0.0) {
            return None;
        }
        Some(Camera { matrix, near, far, fov_degrees, aspect })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unrecognized_image_or_invalid_viewport_has_no_camera() {
        assert!(!install(1, "unknown"));
        assert!(!install(0, BUILD));
        assert_eq!(record(-1), None);
        assert_eq!(record(0), Some(TABLE));
        assert_eq!(record(15), Some(TABLE + 15 * STRIDE));
        assert_eq!(record(16), None);
    }
}
