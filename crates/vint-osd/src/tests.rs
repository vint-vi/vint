use super::*;

#[test]
fn bundled_typefaces_are_the_requested_static_weights() {
    assert_eq!(face(false).name(), Some("Kumbh Sans Medium"));
    assert_eq!(face(true).name(), Some("Kumbh Sans Bold"));
    for c in "VINT 48.5 fps / Préparation".chars() {
        assert!(face(false).has_glyph(c));
    }
}

#[test]
fn figures_keep_their_column_and_cap_height_at_both_weights() {
    for bold in [false, true] {
        for c in '0'..='9' {
            let key = Key {
                display: false,
                c,
                eighths: (EM * 8.) as u16,
                bold,
                wide: false,
                traditional: false,
            };
            let g = Glyph::new(key);
            assert!(figures(bold).has_glyph(c));
            assert_eq!(g.advance, CELL_W as f32);
            assert_eq!(g.mask, figures(bold).rasterize(c, EM).1);
            assert!(g.x >= 0 && g.x + g.width as i32 <= CELL_W as i32);
            assert!((-15..=-13).contains(&g.y));
            let prompt = Glyph::new(Key {
                display: true,
                ..key
            });
            assert_eq!(prompt.mask, display_face().rasterize(c, EM).1);
        }
    }
}

const GRID: Grid = Grid {
    columns: 24,
    margin: 12,
    scale: 1.0,
    width: 312,
    height: 68,
    centred: false,
    char_width: |c| if c == '中' { 2 } else { 1 },
    traditional_cjk: false,
};

fn span(text: &str, column: u16) -> Text<'_> {
    Text {
        text,
        column,
        bold: false,
        colour: ACCENT,
    }
}

fn mask(text: &str, column: u16, head: bool) -> Vec<u8> {
    let mut out = vec![0; (GRID.width * GRID.height) as usize];
    GRID.paint(
        12..if head { 56 } else { 34 },
        head,
        [span(text, column)].into_iter(),
        |at, _, alpha| out[at] = alpha,
    );
    out
}

#[test]
fn wordmark_colours_stop_at_the_end_of_vint() {
    let mut colours = Vec::new();
    let title = Text {
        bold: true,
        ..span("VINT  Settings", 0)
    };
    GRID.paint(12..46, false, [title].into_iter(), |_, rgb, _| {
        colours.push(rgb)
    });
    assert!(colours.contains(&mocha::PEACH));
    assert!(colours.iter().any(|&[r, g, b]| b > r && g > r));
    assert_eq!(colours.last(), Some(&ACCENT));
}

#[test]
fn natural_labels_tabular_counters_and_anchored_values() {
    let right = |m: Vec<u8>| {
        m.iter()
            .enumerate()
            .filter_map(|(i, a)| (*a > 0).then_some(i % GRID.width as usize))
            .max()
            .unwrap()
    };
    assert!(right(mask("WWW", 0, false)) > right(mask("iii", 0, false)) * 2);
    assert_eq!(
        right(mask("1111/", 0, false)),
        right(mask("4444/", 0, false))
    );
    assert_eq!(right(mask("111/", 20, false)), right(mask("4/", 22, false)));
    assert!(right(mask("4/", 22, false)) >= 295);
    for head in [false, true] {
        assert_eq!(right(mask("Я/", 0, head)), right(mask("1/", 0, head)));
        assert_eq!(right(mask("中/", 0, head)), right(mask("11/", 0, head)));
    }
}

#[test]
fn fractional_scales_keep_letters_in_their_rows_and_columns() {
    for scale in [0.5, 0.75, 1.0, 1.125, 1.5, 2.0, 4.0] {
        let px = |x: f32| (x * scale).round() as u32;
        let grid = Grid {
            scale,
            width: px(312.0),
            height: px(68.0),
            ..GRID
        };
        let mut seen = [false; 2];
        let mut anti_alias = false;
        let mut count = 0;
        grid.paint(
            12..34,
            false,
            [
                span("Ångström WWWWWW", 0),
                Text {
                    colour: INK,
                    bold: true,
                    ..span("124 / 188", 15)
                },
            ]
            .into_iter(),
            |at, colour, alpha| {
                let (x, y) = (at as u32 % grid.width, at as u32 / grid.width);
                let second = colour == INK;
                seen[usize::from(second)] = true;
                assert!((px(12.)..px(34.)).contains(&y));
                assert!((px(12.)..px(300.)).contains(&x));
                assert_eq!(second, x >= px(192.));
                anti_alias |= alpha > 0 && alpha < 255;
                count += 1;
            },
        );
        assert!(seen.iter().all(|s| *s) && anti_alias && count > 100);
    }
}

#[test]
fn large_headers_and_panel_truncation() {
    let area = |mask: Vec<u8>| mask.iter().map(|&a| u64::from(a)).sum::<u64>();
    assert!(area(mask("44", 0, true)) > 3 * area(mask("44", 0, false)));
    assert_eq!(mask("A", 23, false), mask("AB", 23, false));
    assert_eq!(area(mask("中", 23, false)), 0);
    assert_eq!(area(mask("xx", 24, false)), 0);
}

#[test]
fn clipped_rows_and_fields_never_wrap_into_the_panel() {
    let paint = |grid: Grid, row| {
        grid.paint(row, true, [span("A", 1)].into_iter(), |_, _, _| {
            panic!("outside the panel")
        });
    };
    paint(GRID, u32::MAX - 1..u32::MAX);
    let mut offscreen = GRID;
    offscreen.margin = u32::MAX;
    paint(offscreen, 12..56);
    let mut too_wide = GRID;
    too_wide.char_width = |_| usize::MAX;
    paint(too_wide, 12..56);
}

#[test]
fn fallback_scripts_are_visible() {
    for c in ['中', 'Я'] {
        assert!(!face(false).has_glyph(c));
        assert!(mask(&c.to_string(), 0, false).into_iter().any(|a| a != 0));
    }
    #[cfg(windows)]
    assert!(
        mask("Я", 0, false) != mask("о", 0, false),
        "Cyrillic requires real letters"
    );
}

#[test]
fn repeated_draws_reuse_the_same_masks() {
    let footprints = || {
        CACHE.with_borrow(|cache| {
            cache
                .glyphs
                .iter()
                .map(|(&key, glyph)| (key, glyph.mask.as_ptr()))
                .collect::<HashMap<_, _>>()
        })
    };
    mask("VINT 481", 0, false);
    let old = footprints();
    assert!(!old.is_empty());
    mask("VINT 814", 0, false);
    assert!(old == footprints());
    mask("VINT 481", 0, true);
    assert!(footprints().len() > old.len());
}

#[test]
fn a_full_cache_keeps_hits_until_a_new_mask_needs_space() {
    let key = Key {
        display: false,
        c: ' ',
        eighths: 1,
        bold: false,
        wide: false,
        traditional: false,
    };
    let mut cache = Cache::default();
    for eighths in 1..=Cache::MAX_GLYPHS as u16 {
        cache.with_glyph(Key { eighths, ..key }, |_| {});
    }
    cache.with_glyph(key, |_| {});
    assert_eq!(cache.glyphs.len(), Cache::MAX_GLYPHS);
    let letter = Key {
        c: 'A',
        eighths: 152,
        ..key
    };
    cache.with_glyph(letter, |_| {});
    assert_eq!(cache.glyphs.len(), 1);
    assert!(cache.bytes > 0);

    // Simulate a cache one byte short of its budget, then add a letter.
    cache.bytes = Cache::MAX_BYTES - 1;
    let next = Key { c: 'B', ..letter };
    cache.with_glyph(next, |glyph| assert!(glyph.mask.len() > 1));
    assert_eq!(cache.glyphs.len(), 1);
    assert_eq!(cache.bytes, cache.glyphs[&next].mask.len());

    // A mask larger than the budget is drawn without evicting the new letter.
    let huge = Key {
        c: 'W',
        eighths: 3000 * 8,
        ..key
    };
    let mut seen = 0;
    cache.with_glyph(huge, |glyph| seen = glyph.mask.len());
    assert!(seen > Cache::MAX_BYTES);
    assert_eq!(cache.glyphs.len(), 1);
    assert_eq!(cache.bytes, cache.glyphs[&next].mask.len());
}

// VINT, 2026-12-30. Baseline-positioned native text uses the same glyphs as the grid.
#[test]
fn raster_for_the_native_cache_preserves_weights_figures_and_fallback() {
    for (c, bold, display) in [
        ('1', false, false),
        ('1', true, false),
        ('A', true, false),
        ('V', false, true),
    ] {
        let g = rasterize(c, 19, bold, display).unwrap();
        let grid = Glyph::new(Key {
            display,
            c,
            eighths: 19 * 8,
            bold,
            wide: false,
            traditional: false,
        });
        assert_eq!(g.origin, [grid.x, grid.y]);
        assert_eq!((g.width, g.advance), (grid.width, grid.advance));
        assert_eq!(g.mask, grid.mask);
    }
    assert!(rasterize('A', 0, true, false).is_none());
    assert!(rasterize('\u{10ffff}', 19, false, false).is_none());
}

#[test]
fn gauges_are_bounded_and_keep_an_open_base() {
    let pixels = |f: f32| {
        let mut result = Vec::new();
        super::gauge(30, f, |x, y, on, a| {
            assert!(x < 30 && y < 30);
            assert!(y < 26 || !(12..=17).contains(&x));
            if a > 0 {
                result.push(on);
            }
        });
        result
    };
    let half = pixels(0.5);
    assert!(!half.is_empty());
    assert_eq!(half.iter().filter(|&&on| on).count() * 2, half.len());
    assert!(pixels(-1.).iter().all(|&on| !on));
    assert!(pixels(1.5).iter().all(|&on| on));
    assert!(pixels(f32::NAN).is_empty());
}
