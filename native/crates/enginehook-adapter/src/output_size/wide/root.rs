//! The interface's root for the shape of this start.
//!
//! The title lays its interface out in a root whose size it reads at every
//! use: the pane layout anchors each pane to an edge or the centre of the
//! root, or stretches it over the root, the interface viewport's window is the
//! root, and the plane the interface is drawn on has the same size. A root of
//! the authored height and of the output's shape is therefore the title's own
//! layout on a wider screen: edge panes at the screen's edges, centred panes
//! in the middle, nothing stretched when the present puts the plane on the
//! output.
//!
//! At the authored shape (16:9) the root is the authored size itself, the
//! same numbers as before this module.

use enginehook_contract::refusal::Refusal;

use crate::output_size::EMPTY_OUTPUT;

/// The widest side a D3D12 texture has (`D3D12_REQ_TEXTURE2D_U_OR_V_DIMENSION`):
/// the root is the size of the plane the interface is drawn on.
pub const TEXTURE_SIDE: u32 = 16384;

/// The shape gives a root wider than a texture.
pub(in crate::output_size) const ROOT_TOO_WIDE: Refusal = Refusal::new("output-size-root-too-wide");

/// The root for a start whose client is `client`, under the title's
/// `authored` layout: the authored size unless the client is wider than it,
/// then the authored height and the client's shape (an even width).
pub fn root(authored: (u32, u32), client: (u32, u32)) -> Result<(u32, u32), Refusal> {
    if client.0 == 0 || client.1 == 0 || authored.0 == 0 || authored.1 == 0 {
        return Err(EMPTY_OUTPUT);
    }
    let (aw, ah) = (u64::from(authored.0), u64::from(authored.1));
    let (cw, ch) = (u64::from(client.0), u64::from(client.1));
    if cw * ah <= ch * aw {
        return Ok(authored);
    }
    // Nearest whole width, then even.
    let width = ((ah * cw * 2 + ch) / (ch * 2) + 1) & !1;
    if width > u64::from(TEXTURE_SIDE) {
        return Err(ROOT_TOO_WIDE);
    }
    Ok((width as u32, authored.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    const AUTHORED: (u32, u32) = (3840, 2160);

    #[test]
    fn a_16_9_client_keeps_the_authored_root() {
        for client in [(1280, 720), (1920, 1080), (2560, 1440), (3840, 2160), (7680, 4320)] {
            assert_eq!(root(AUTHORED, client), Ok(AUTHORED), "{client:?}");
        }
    }

    #[test]
    fn a_narrower_client_keeps_the_authored_root() {
        assert_eq!(root(AUTHORED, (1920, 1200)), Ok(AUTHORED));
        assert_eq!(root(AUTHORED, (1600, 1200)), Ok(AUTHORED));
    }

    #[test]
    fn a_wider_client_gives_its_shape_at_the_authored_height() {
        assert_eq!(root(AUTHORED, (2560, 1080)), Ok((5120, 2160)));
        assert_eq!(root(AUTHORED, (3440, 1440)), Ok((5160, 2160)));
        assert_eq!(root(AUTHORED, (3840, 1600)), Ok((5184, 2160)));
        assert_eq!(root(AUTHORED, (5120, 2160)), Ok((5120, 2160)));
        assert_eq!(root(AUTHORED, (3840, 1080)), Ok((7680, 2160)));
        assert_eq!(root(AUTHORED, (5120, 1440)), Ok((7680, 2160)));
        // An odd quotient is made even.
        assert_eq!(root(AUTHORED, (1366, 720)).unwrap().0 % 2, 0);
    }

    #[test]
    fn an_empty_or_too_wide_shape_is_refused_by_name() {
        assert_eq!(root(AUTHORED, (0, 1080)).unwrap_err().name(), "output-size-empty");
        assert_eq!(root(AUTHORED, (16000, 1080)).unwrap_err().name(), "output-size-root-too-wide");
    }
}
