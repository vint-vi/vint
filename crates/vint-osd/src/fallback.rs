//! Windows fallback for characters outside Kumbh Sans's repertoire.

use std::ptr::null_mut;
use std::sync::OnceLock;
use windows_sys::Win32::Foundation::SIZE;
use windows_sys::Win32::Graphics::Gdi::*;

fn make_font(name: &[u16], height: i32) -> HFONT {
    // SAFETY: installed() and its font probes supply NUL-terminated names.
    unsafe {
        CreateFontW(
            -height,
            0,
            0,
            0,
            FW_NORMAL as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET.into(),
            0,
            0,
            ANTIALIASED_QUALITY.into(),
            0,
            name.as_ptr(),
        )
    }
}

fn installed(families: &[&str]) -> Vec<u16> {
    let wide = |name: &str| name.encode_utf16().chain([0]).collect::<Vec<u16>>();
    // SAFETY: each selected font is restored and deleted before deleting the DC.
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return wide(families[0]);
        }
        let found = families.iter().copied().find(|family| {
            let font = make_font(&wide(family), 16);
            if font.is_null() {
                return false;
            }
            let old = SelectObject(dc, font);
            if old.is_null() {
                DeleteObject(font);
                return false;
            }
            let mut got = [0u16; 64];
            let len = GetTextFaceW(dc, got.len() as i32, got.as_mut_ptr());
            SelectObject(dc, old);
            DeleteObject(font);
            let len = usize::try_from(len).unwrap_or(0).min(got.len());
            let got = String::from_utf16_lossy(&got[..len]);
            got.trim_end_matches('\0').eq_ignore_ascii_case(family)
        });
        DeleteDC(dc);
        wide(found.unwrap_or(families[0]))
    }
}

fn face_for(wide: bool, traditional: bool) -> &'static [u16] {
    static OTHER: OnceLock<Vec<u16>> = OnceLock::new();
    static SC: OnceLock<Vec<u16>> = OnceLock::new();
    static TC: OnceLock<Vec<u16>> = OnceLock::new();
    if !wide {
        OTHER.get_or_init(|| installed(&["Consolas", "Segoe UI", "Tahoma"]))
    } else if traditional {
        TC.get_or_init(|| {
            installed(&[
                "Microsoft JhengHei UI",
                "Microsoft JhengHei",
                "Microsoft YaHei UI",
            ])
        })
    } else {
        SC.get_or_init(|| installed(&["Microsoft YaHei UI", "Microsoft YaHei", "SimHei"]))
    }
}

pub(super) fn rasterize(
    c: char,
    width: u32,
    height: u32,
    wide: bool,
    traditional: bool,
) -> Option<Vec<u8>> {
    let face = face_for(wide, traditional);
    let mut utf16 = [0u16; 2];
    let text = c.encode_utf16(&mut utf16);
    let count = text.len() as i32;
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: the u16 size in eighths of a pixel limits the 32-bit DIB to
    // 10,348 by 7,761 pixels. Its rows need no padding. GdiFlush completes
    // the draw before reading the pixels. Restore selections before deletion.
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return None;
        }
        let mut bits = null_mut();
        let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        let font = make_font(face, ((height as f32 * 0.88).round() as i32).max(8));
        let mut mask = None;
        if !bmp.is_null() && !font.is_null() && !bits.is_null() {
            let old_bmp = SelectObject(dc, bmp);
            let old_font = SelectObject(dc, font);
            let mut extent = SIZE::default();
            // A failed measurement must fall back with the original advance.
            // Using a zero extent would shift the glyph into the bottom right.
            if !old_bmp.is_null()
                && !old_font.is_null()
                && SetBkMode(dc, TRANSPARENT as i32) != 0
                && SetTextColor(dc, 0x00FF_FFFF) != CLR_INVALID
                && GetTextExtentPoint32W(dc, text.as_ptr(), count, &mut extent) != 0
            {
                let total = (width * height) as usize;
                std::ptr::write_bytes(bits.cast::<u32>(), 0, total);
                let x = ((width as i32 - extent.cx) / 2).max(0);
                let y = ((height as i32 - extent.cy) / 2).max(0);
                if TextOutW(dc, x, y, text.as_ptr(), count) != 0 && GdiFlush() != 0 {
                    let pixels = std::slice::from_raw_parts(bits.cast::<u32>(), total);
                    let alpha: Vec<u8> = pixels
                        .iter()
                        .map(|pixel| {
                            let [b, g, r, _] = pixel.to_le_bytes();
                            ((u16::from(r) + 2 * u16::from(g) + u16::from(b)) / 4) as u8
                        })
                        .collect();
                    if c.is_whitespace() || alpha.iter().any(|&a| a != 0) {
                        mask = Some(alpha);
                    }
                }
            }
            if !old_font.is_null() {
                SelectObject(dc, old_font);
            }
            if !old_bmp.is_null() {
                SelectObject(dc, old_bmp);
            }
        }
        if !font.is_null() {
            DeleteObject(font);
        }
        if !bmp.is_null() {
            DeleteObject(bmp);
        }
        DeleteDC(dc);
        mask
    }
}
