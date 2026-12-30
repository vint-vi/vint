//! How much detail the title asks of every streamed texture.

/// Percent of the title's own detail scale (seam `policy/texture-detail`). At
/// 50 a texture gives up its finest level at half the distance: one level less
/// nearly everywhere. The title's own lowest scale is 50 too.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextureDetail {
    /// The title's own: nothing is written.
    #[default]
    Full,
    P90,
    P80,
    P70,
    P60,
    P50,
}

impl TextureDetail {
    pub const ALL: [TextureDetail; 6] = [
        TextureDetail::P50,
        TextureDetail::P60,
        TextureDetail::P70,
        TextureDetail::P80,
        TextureDetail::P90,
        TextureDetail::Full,
    ];

    /// The value in the settings file.
    pub const fn key(self) -> &'static str {
        match self {
            TextureDetail::Full => "100",
            TextureDetail::P90 => "90",
            TextureDetail::P80 => "80",
            TextureDetail::P70 => "70",
            TextureDetail::P60 => "60",
            TextureDetail::P50 => "50",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TextureDetail::Full => enginehook_text::t::COMMON_DEFAULT.get(),
            TextureDetail::P90 => "90 %",
            TextureDetail::P80 => "80 %",
            TextureDetail::P70 => "70 %",
            TextureDetail::P60 => "60 %",
            TextureDetail::P50 => "50 %",
        }
    }

    pub const fn percent(self) -> u8 {
        match self {
            TextureDetail::Full => 100,
            TextureDetail::P90 => 90,
            TextureDetail::P80 => 80,
            TextureDetail::P70 => 70,
            TextureDetail::P60 => 60,
            TextureDetail::P50 => 50,
        }
    }
}
