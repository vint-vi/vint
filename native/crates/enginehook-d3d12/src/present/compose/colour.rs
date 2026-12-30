use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_TYPE,
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8X8_UNORM, DXGI_FORMAT_R10G10B10A2_UNORM,
    DXGI_FORMAT_R8G8B8A8_UNORM,
};

use super::refuse;
use crate::error::Result;

/// The host's destination colour policy for a flip chain.
///
/// The title states no destination colour: it never creates a swap chain or
/// calls `SetColorSpace1`, and its display record is format, flag and timing
/// only. The plane colour at `+0x28` is a source fact the present decode
/// checks; the chain's space is the host's policy for its format.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HostColour {
    /// Full-range gamma-2.2 BT.709 RGB: what DXGI defines the eight-bit UNORM
    /// chain formats to be; plane colour code `0`.
    Sdr709,
    /// HDR10: ST 2084 (PQ) BT.2020 in ten bits; plane colour code `0x0C`.
    /// The run's decision (`enginehook_contract::hdr`), which the title is
    /// told when it asks.
    Hdr10,
}

impl HostColour {
    /// The DXGI colour space the chain is created in.
    pub const fn dxgi(self) -> DXGI_COLOR_SPACE_TYPE {
        match self {
            HostColour::Sdr709 => DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            HostColour::Hdr10 => DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020,
        }
    }

    /// The chain's image format: the title's display-target format of that
    /// output (display mode 2, and mode 0 under HDR), so one plane of the
    /// chain's size is a plain copy.
    pub const fn chain_format(self) -> DXGI_FORMAT {
        match self {
            HostColour::Sdr709 => DXGI_FORMAT_R8G8B8A8_UNORM,
            HostColour::Hdr10 => DXGI_FORMAT_R10G10B10A2_UNORM,
        }
    }

    /// The colour of a plane's colour-space code at `+0x28`: 0 or `0x0C`.
    pub const fn of_plane(code: u32) -> Option<HostColour> {
        match code {
            0 => Some(HostColour::Sdr709),
            0x0C => Some(HostColour::Hdr10),
            _ => None,
        }
    }

    /// This run's: HDR10 when the boot chose an HDR screen.
    pub fn of_run() -> HostColour {
        if enginehook_contract::hdr::output().is_some() { HostColour::Hdr10 } else { HostColour::Sdr709 }
    }
}

/// The host policy for a chain format: the eight-bit SDR family, the ten-bit
/// HDR10 format, or none.
pub const fn host_colour(destination: DXGI_FORMAT) -> Option<HostColour> {
    match destination {
        DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8X8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM => {
            Some(HostColour::Sdr709)
        }
        DXGI_FORMAT_R10G10B10A2_UNORM => Some(HostColour::Hdr10),
        _ => None,
    }
}

/// The flip chain's colour space for a destination format, or
/// `present-host-colour-unconfigured`.
pub fn chain_color_space(destination: DXGI_FORMAT) -> Result<DXGI_COLOR_SPACE_TYPE> {
    host_colour(destination)
        .map(HostColour::dxgi)
        .ok_or_else(|| refuse("present-host-colour-unconfigured"))
}
