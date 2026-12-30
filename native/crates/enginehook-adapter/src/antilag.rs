//! Seam `policy/anti-lag`: AMD Anti-Lag 2, behind the optional `anti_lag`
//! settings key (off by default, next launch). With the key on the driver is
//! asked for it when the device is made, and `frame/start` gives it its delay
//! before each game tick. With the key off no driver call is made. A card or driver without it is no fault: the game
//! runs without, and the log and the menu say why.

/// Seam of Anti-Lag 2.
pub const SEAM: &str = "policy/anti-lag";

/// AMD's PCI vendor id.
const AMD: u32 = 0x1002;
/// The menu's reasons, on the row that is then closed.
const OTHER_CARD: &str = "Only with an AMD graphics card";
const NO_DRIVER: &str = "This graphics driver has no Anti-Lag 2";

/// Turns Anti-Lag 2 on for the device just made, if the setting asks and the
/// card and driver have it.
pub fn start(open: &enginehook_d3d12::device::DeviceOpen) {
    let asked = enginehook_settings::hub::settings().anti_lag;
    let why = if open.adapter().vendor != AMD {
        Some(("anti-lag-other-card", OTHER_CARD))
    } else if asked {
        enginehook_d3d12::antilag::enable(open.device()).err().map(|name| (name, NO_DRIVER))
    } else {
        None
    };
    let Some((name, text)) = why else { return };
    enginehook_settings::model::set_no_anti_lag(text);
    if asked {
        tracing::warn!(reason = name, "anti-lag: asked for, not available; the game runs without it");
    }
}
