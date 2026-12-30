use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use enginehook_keys::controls::{
    PadControl, VK_BACK, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_TAB, VK_UP,
};
use enginehook_formats::gfx::{
    Change, Contour, Depth, Edge, Movie, Placement, Point, Sprite,
};

#[cfg(windows)]
mod font;
#[cfg(windows)]
pub mod hook;
mod live;
mod playstation;
pub mod shown;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// The player's keys.
    KeyCaps,
    PlayStation,
}

#[derive(Debug, Clone, Copy)]
pub struct PointerOffset(pub u32);

#[derive(Debug, Clone, Copy)]
pub struct CodeOffset(pub u32);

#[derive(Debug, Clone, Copy)]
pub struct HookOffsets {
    pub movie_address_builder: PointerOffset,
    pub string_assign: CodeOffset,
}

const ICONS: &[(u32, &[PadControl])] = {
    use PadControl as C;
    const LEFT: &[PadControl] = &[
        C::LeftStickUp,
        C::LeftStickLeft,
        C::LeftStickDown,
        C::LeftStickRight,
    ];
    const RIGHT: &[PadControl] = &[
        C::RightStickUp,
        C::RightStickLeft,
        C::RightStickDown,
        C::RightStickRight,
    ];
    const PAD: &[PadControl] = &[C::Up, C::Down, C::Left, C::Right];
    &[
        (4, &[C::Up]),
        (5, &[C::Down]),
        (6, &[C::Left]),
        (7, &[C::Right]),
        (8, PAD),
        (9, PAD),
        (10, &[C::Up, C::Down]),
        (11, &[C::Left, C::Right]),
        (12, &[C::LeftStickUp]),
        (13, &[C::LeftStickDown]),
        (14, &[C::LeftStickLeft]),
        (15, &[C::LeftStickRight]),
        (16, &[C::LeftStick]),
        (17, LEFT),
        (18, &[C::LeftStickUp, C::LeftStickDown]),
        (19, &[C::LeftStickLeft, C::LeftStickRight]),
        (20, LEFT),
        (21, &[C::RightStickUp]),
        (22, &[C::RightStickDown]),
        (23, &[C::RightStickLeft]),
        (24, &[C::RightStickRight]),
        (25, &[C::RightStick]),
        (26, RIGHT),
        (27, &[C::RightStickUp, C::RightStickDown]),
        (28, &[C::RightStickLeft, C::RightStickRight]),
        (29, RIGHT),
        (30, &[C::A]),
        (31, &[C::B]),
        (32, &[C::X]),
        (33, &[C::Y]),
        (34, &[C::LeftShoulder]),
        (35, &[C::LeftTrigger]),
        (36, &[C::RightShoulder]),
        (37, &[C::RightTrigger]),
        (38, &[C::Menu]),
        (39, &[C::View]),
        (58, LEFT),
        (59, RIGHT),
    ]
};

const FEWEST_ICONS: usize = 20;
const FACE_BUTTONS: [PadControl; 4] = [PadControl::A, PadControl::B, PadControl::X, PadControl::Y];

const CELL_TWIPS: i32 = 1280;
const CAP_MARGIN_TWIPS: i32 = 50;
const CAP_RADIUS_TWIPS: i32 = 220;
const LABEL_MARGIN_TWIPS: i32 = 250;
const TALLEST_ROW_TWIPS: f64 = 640.0;

const WHITE: [u8; 4] = [0xFF; 4];
const BLACK: [u8; 4] = [0, 0, 0, 0xFF];

pub(crate) type EmPoint = [f64; 2];

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Glyph {
    pub(crate) contours: Vec<Contour<EmPoint>>,
    pub(crate) advance_ems: f64,
}

fn key_label(virtual_key: u8) -> Option<&'static str> {
    const LETTERS: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    const DIGITS: &str = "0123456789";
    Some(match virtual_key {
        0x01 => "LMB",
        0x02 => "RMB",
        0x04 => "MMB",
        0x05 => "M4",
        0x06 => "M5",
        VK_BACK => "\u{232B}",
        VK_TAB => "Tab",
        VK_RETURN => "\u{21B5}",
        0x10 | 0xA0 | 0xA1 => "Shift",
        0x11 | 0xA2 | 0xA3 => "Ctrl",
        0x12 | 0xA4 | 0xA5 => "Alt",
        VK_ESCAPE => "Esc",
        0x20 => "Space",
        0x14 => "Caps",
        0x21 => "PgUp",
        0x22 => "PgDn",
        0x23 => "End",
        0x24 => "Home",
        0x2D => "Ins",
        0x2E => "Del",
        // The wheel's two directions, as `enginehook_keys::bindings` codes them.
        0x0E => "MW\u{2191}",
        0x0F => "MW\u{2193}",
        VK_LEFT => "\u{2190}",
        VK_UP => "\u{2191}",
        VK_RIGHT => "\u{2192}",
        VK_DOWN => "\u{2193}",
        b'0'..=b'9' => {
            let at = usize::from(virtual_key - b'0');
            DIGITS.get(at..=at)?
        }
        b'A'..=b'Z' => {
            let letter = PRINTED.get().map_or(virtual_key, |p| p[usize::from(virtual_key - b'A')]);
            let at = usize::from(letter.wrapping_sub(b'A'));
            LETTERS.get(at..=at)?
        }
        _ => return None,
    })
}

static PRINTED: OnceLock<[u8; 26]> = OnceLock::new();

pub fn use_printed_letters(printed: [u8; 26]) -> bool {
    PRINTED.set(printed).is_ok()
}

/// Every text of [`key_label`], once each.
fn all_labels() -> Vec<&'static str> {
    let mut all = Vec::new();
    for label in (1..=u8::MAX).filter_map(key_label) {
        if !all.contains(&label) {
            all.push(label);
        }
    }
    all
}

/// The label of the key of each control; `None` when one has none.
fn labels_for(bound: &[(PadControl, Vec<u8>)], controls: &[PadControl]) -> Option<Vec<&'static str>> {
    // One picture of the whole directional pad shows the arrows.
    let arrow = |key: &u8| [VK_UP, VK_DOWN, VK_LEFT, VK_RIGHT].contains(key);
    controls
        .iter()
        .map(|&control| {
            let keys = || bound.iter().filter(|(to, _)| *to == control).flat_map(|(_, keys)| keys);
            let of_many = keys().find(|key| controls.len() > 1 && arrow(key));
            of_many.into_iter().chain(keys()).find_map(|&key| key_label(key))
        })
        .collect()
}

fn cap() -> Contour {
    let (low, high) = (CAP_MARGIN_TWIPS, CELL_TWIPS - CAP_MARGIN_TWIPS);
    let (near, far) = (low + CAP_RADIUS_TWIPS, high - CAP_RADIUS_TWIPS);
    let point = |x, y| Point { x, y };
    let corner = |cx, cy, x, y| Edge::Curve {
        control: point(cx, cy),
        to: point(x, y),
    };
    Contour {
        start: point(near, low),
        edges: vec![
            Edge::Line(point(far, low)),
            corner(high, low, high, near),
            Edge::Line(point(high, far)),
            corner(high, high, far, high),
            Edge::Line(point(near, high)),
            corner(low, high, low, far),
            Edge::Line(point(low, near)),
            corner(low, low, near, low),
        ],
    }
}

/// A mouse seen from above, for the cap: its outline and the wheel.
fn mouse() -> Vec<Contour> {
    use playstation::{CELL_MIDDLE, ring, rounded, rounded_box};
    let [x, y] = CELL_MIDDLE;
    let mut drawn = ring(rounded_box([x, y], [260.0, 420.0], 250.0), &rounded_box([x, y], [205.0, 365.0], 195.0));
    drawn.push(rounded_box([x, y - 200.0], [40.0, 100.0], 40.0));
    rounded(&drawn)
}

/// The outlines of `text`, as large as fits in the middle of the cell.
fn label(text: &str, glyphs: &HashMap<char, Glyph>) -> Option<Vec<Contour>> {
    let mut contours: Vec<Contour<EmPoint>> = Vec::new();
    let mut pen = 0.0;
    for character in text.chars() {
        let glyph = glyphs.get(&character)?;
        contours.extend(glyph.contours.iter().map(|contour| contour.map(|[x, y]| [x + pen, -y])));
        pen += glyph.advance_ems;
    }
    let extent = |axis: usize| {
        contours
            .iter()
            .flat_map(Contour::points)
            .fold((f64::MAX, f64::MIN), |(low, high), point| (low.min(point[axis]), high.max(point[axis])))
    };
    let ((left, right), (top, bottom)) = (extent(0), extent(1));
    if !(right > left && bottom > top) {
        return None;
    }
    let room = f64::from(CELL_TWIPS - 2 * LABEL_MARGIN_TWIPS);
    let scale = (room / (right - left)).min(TALLEST_ROW_TWIPS / (bottom - top));
    let middle = f64::from(CELL_TWIPS) / 2.0;
    #[expect(clippy::cast_possible_truncation, reason = "a position inside one icon cell")]
    let twips = |[x, y]: EmPoint| Point {
        x: (middle + (x - (left + right) / 2.0) * scale).round() as i32,
        y: (middle + (y - (top + bottom) / 2.0) * scale).round() as i32,
    };
    Some(contours.iter().map(|contour| contour.map(twips)).collect())
}

fn icon_number(name: &[u8]) -> Option<u32> {
    let digits = name.get(name.iter().rposition(|&byte| byte == b'_')? + 1..)?;
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(digits).ok()?.parse().ok()
}

fn still_shapes(sprite: &Sprite) -> Option<Vec<u16>> {
    let mut placed: Vec<(Depth, u16)> = sprite
        .placements
        .iter()
        .map(|placement| match placement.change {
            Change::Place(character) if placement.frame == 0 => Some((placement.depth, character)),
            Change::Place(_)
            | Change::Mask(_)
            | Change::Replace(_)
            | Change::Modify
            | Change::Remove
            | Change::Unread => None,
        })
        .collect::<Option<_>>()?;
    placed.sort_unstable();
    if placed.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return None;
    }
    Some(placed.into_iter().map(|(_, shape)| shape).collect())
}

fn controls(number: u32) -> Option<&'static [PadControl]> {
    ICONS
        .iter()
        .find(|(known, _)| *known == number)
        .map(|(_, controls)| *controls)
}

fn uses(sprites: &[Sprite], timeline: &[Placement]) -> Option<HashMap<u16, u32>> {
    let mut uses = HashMap::new();
    let placements = sprites
        .iter()
        .flat_map(|sprite| &sprite.placements)
        .chain(timeline);
    for placement in placements {
        match placement.change {
            Change::Place(character) | Change::Mask(character) | Change::Replace(character) => {
                *uses.entry(character).or_insert(0) += 1;
            }
            Change::Modify | Change::Remove => {}
            Change::Unread => return None,
        }
    }
    Some(uses)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    NotIconMovie,
    Unreadable,
    NothingDrawn,
}

struct Icons<'a> {
    movie: Movie<'a>,
    icons: Vec<(u32, Vec<u16>)>,
}

fn read_icons(movie: &[u8]) -> Result<Icons<'_>, Refusal> {
    let movie = Movie::parse(movie).ok_or(Refusal::NotIconMovie)?;
    let mut numbers = HashSet::new();
    let mut wanted: HashMap<u16, u32> = HashMap::new();
    for (sprite, name) in movie.classes().ok_or(Refusal::NotIconMovie)? {
        let Some(number) = icon_number(name).filter(|&n| controls(n).is_some()) else {
            continue;
        };
        if numbers.insert(number) {
            wanted.entry(sprite).or_insert(number);
        }
    }
    let has_icon = |button: PadControl| {
        ICONS
            .iter()
            .any(|&(number, controls)| controls == [button] && numbers.contains(&number))
    };
    if numbers.len() < FEWEST_ICONS || !FACE_BUTTONS.into_iter().all(has_icon) {
        return Err(Refusal::NotIconMovie);
    }
    if movie.defines_buttons() {
        return Err(Refusal::Unreadable);
    }
    let sprites = movie.sprites().ok_or(Refusal::Unreadable)?;
    let timeline = movie.timeline().ok_or(Refusal::Unreadable)?;
    let uses = uses(&sprites, &timeline).ok_or(Refusal::Unreadable)?;
    let mut icons: Vec<(u32, Vec<u16>)> = sprites
        .iter()
        .filter_map(|sprite| Some((wanted.remove(&sprite.id)?, still_shapes(sprite)?)))
        .collect();
    if icons.iter().filter(|(_, shapes)| shapes.len() >= 2).count() < FEWEST_ICONS {
        return Err(Refusal::NotIconMovie);
    }
    let definitions = movie.shape_counts();
    icons.retain(|(_, shapes)| {
        shapes
            .iter()
            .all(|shape| uses.get(shape) == Some(&1) && definitions.get(shape) == Some(&1))
    });
    Ok(Icons { movie, icons })
}

#[cfg(test)]
pub(crate) mod fixtures {
    use super::ICONS;

    pub(crate) const END: u16 = 0;
    pub(crate) const SHOW_FRAME: u16 = 1;
    pub(crate) const PLACE_OBJECT_2: u16 = 26;
    pub(crate) const DEFINE_SHAPE_3: u16 = 32;
    pub(crate) const DEFINE_SPRITE: u16 = 39;
    pub(crate) const PLACE_OBJECT_3: u16 = 70;
    pub(crate) const SYMBOL_CLASS: u16 = 76;

    pub(crate) const FIRST_SPRITE: u16 = 60_000;

    pub(crate) fn tag(code: u16, body: &[u8]) -> Vec<u8> {
        let mut bytes = ((code << 6) | 0x3F).to_le_bytes().to_vec();
        bytes.extend(u32::try_from(body.len()).unwrap().to_le_bytes());
        bytes.extend(body);
        bytes
    }

    pub(crate) fn place(depth: u16, shape: u16) -> Vec<u8> {
        let mut body = vec![0b110];
        body.extend(depth.to_le_bytes());
        body.extend(shape.to_le_bytes());
        tag(PLACE_OBJECT_2, &body)
    }

    pub(crate) fn mask(depth: u16, shape: u16) -> Vec<u8> {
        let mut body = vec![0x46];
        body.extend(depth.to_le_bytes());
        body.extend(shape.to_le_bytes());
        tag(PLACE_OBJECT_2, &body)
    }

    pub(crate) fn picture(id: u16) -> Vec<u8> {
        [id.to_le_bytes(), [0xAB, 0xCD]].concat()
    }

    pub(crate) fn movie(
        shapes: &[u16],
        sprites: &[(u16, Vec<Vec<u8>>)],
        classes: &[(u16, String)],
    ) -> Vec<u8> {
        let mut bytes = b"GFX\x0b\0\0\0\0\0\0\x1e\x01\0".to_vec();
        for &shape in shapes {
            bytes.extend(tag(DEFINE_SHAPE_3, &picture(shape)));
        }
        for (id, own) in sprites {
            let mut body = [id.to_le_bytes(), [0, 0]].concat();
            body.extend(own.concat());
            body.extend(tag(END, &[]));
            bytes.extend(tag(DEFINE_SPRITE, &body));
        }
        let mut table = u16::try_from(classes.len()).unwrap().to_le_bytes().to_vec();
        for (id, name) in classes {
            table.extend(id.to_le_bytes());
            table.extend(name.bytes());
            table.push(0);
        }
        bytes.extend(tag(SYMBOL_CLASS, &table));
        bytes.extend(tag(END, &[]));
        let len = u32::try_from(bytes.len()).unwrap().to_le_bytes();
        bytes[4..8].copy_from_slice(&len);
        bytes
    }

    pub(crate) fn known_icons() -> Vec<(u32, Vec<u16>)> {
        ICONS
            .iter()
            .map(|&(number, _)| {
                let first = 100 * u16::try_from(number).unwrap();
                (number, vec![first, first + 1, first + 2])
            })
            .collect()
    }

    pub(crate) struct Parts {
        pub(crate) shapes: Vec<u16>,
        pub(crate) sprites: Vec<(u16, Vec<Vec<u8>>)>,
        pub(crate) classes: Vec<(u16, String)>,
    }

    impl Parts {
        pub(crate) fn movie(&self) -> Vec<u8> {
            movie(&self.shapes, &self.sprites, &self.classes)
        }
    }

    pub(crate) fn parts(icons: &[(u32, Vec<u16>)]) -> Parts {
        let mut shapes: Vec<u16> = icons
            .iter()
            .flat_map(|(_, shapes)| shapes.clone())
            .collect();
        shapes.sort_unstable();
        shapes.dedup();
        let sprite = |index: usize| FIRST_SPRITE + u16::try_from(index).unwrap();
        let sprites = icons
            .iter()
            .enumerate()
            .map(|(index, (_, shapes))| {
                let placed = (1..).zip(shapes).map(|(depth, &shape)| place(depth, shape));
                (sprite(index), placed.collect())
            })
            .collect();
        let classes = icons
            .iter()
            .enumerate()
            .map(|(index, (number, _))| (sprite(index), super::live::titles_name(*number)))
            .collect();
        Parts {
            shapes,
            sprites,
            classes,
        }
    }

    pub(crate) fn icon_movie(icons: &[(u32, Vec<u16>)]) -> Vec<u8> {
        parts(icons).movie()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::time::{Duration, Instant};

    use enginehook_keys::controls::{PadControl, VK_BACK, VK_RETURN, fallback_key};
    use enginehook_formats::gfx::{Contour, Edge, Point};

    use super::fixtures::{PLACE_OBJECT_3, SHOW_FRAME, icon_movie, known_icons, mask, parts, place, tag};
    use super::{Glyph, ICONS, Refusal, all_labels, controls, icon_number, key_label, label, labels_for, read_icons};

    fn square(_: char) -> Option<Glyph> {
        Some(Glyph {
            contours: vec![Contour {
                start: [0.0, 0.0],
                edges: [[0.0, 0.5], [0.5, 0.5], [0.5, 0.0], [0.0, 0.0]]
                    .map(Edge::Line)
                    .to_vec(),
            }],
            advance_ems: 0.6,
        })
    }

    fn squares(text: &str) -> HashMap<char, Glyph> {
        text.chars()
            .filter_map(|character| Some((character, square(character)?)))
            .collect()
    }

    fn with_first_tag(movie: &[u8], tag: &[u8]) -> Vec<u8> {
        let mut bytes = [&movie[..13], tag, &movie[13..]].concat();
        let len = u32::try_from(bytes.len()).unwrap().to_le_bytes();
        bytes[4..8].copy_from_slice(&len);
        bytes
    }

    fn read(movie: &[u8]) -> Result<Vec<(u32, Vec<u16>)>, Refusal> {
        read_icons(movie).map(|icons| icons.icons)
    }

    /// `movie` has every known icon but the first, number 4.
    fn all_but_the_first(movie: &[u8]) {
        let mut icons = known_icons();
        assert_eq!(icons.remove(0).0, 4);
        assert_eq!(read(movie), Ok(icons));
    }

    #[test]
    fn every_known_icon_is_read_with_its_shapes_from_the_back() {
        let mut icons = known_icons();
        icons.push((3, vec![1, 2]));
        assert_eq!(read(&icon_movie(&icons)), Ok(known_icons()));
        let mut parts = parts(&known_icons());
        for ((_, own), (_, shapes)) in parts.sprites.iter_mut().zip(&known_icons()) {
            *own = (1..=3).zip(shapes).rev().map(|(depth, &shape)| place(depth, shape)).collect();
        }
        assert_eq!(read(&parts.movie()), Ok(known_icons()), "by depth, not by the order of the tags");
    }

    #[test]
    fn a_movie_with_few_known_icons_is_not_the_icon_movie() {
        let mut icons = known_icons();
        icons.retain(|&(number, _)| number >= 21);
        icons.truncate(19);
        icons.push((3, vec![1, 2]));

        assert_eq!(read(&icon_movie(&icons)), Err(Refusal::NotIconMovie));
        assert_eq!(read(b"GFX"), Err(Refusal::NotIconMovie));
    }

    #[test]
    fn a_movie_with_few_icons_of_two_shapes_is_not_the_icon_movie() {
        let icons: Vec<(u32, Vec<u16>)> = known_icons()
            .into_iter()
            .map(|(number, shapes)| (number, shapes[..1].to_vec()))
            .collect();

        assert_eq!(read(&icon_movie(&icons)), Err(Refusal::NotIconMovie));
    }

    #[test]
    fn a_movie_with_a_button_leaves_its_icons_alone() {
        let button = tag(34, &[1, 0, 0, 0, 0, 0]);
        let movie = with_first_tag(&icon_movie(&known_icons()), &button);

        assert_eq!(read(&movie), Err(Refusal::Unreadable));
    }

    #[test]
    fn a_movie_without_the_face_buttons_is_not_the_icon_movie() {
        let mut icons = known_icons();
        icons.retain(|&(number, _)| number != 33);

        assert_eq!(read(&icon_movie(&icons)), Err(Refusal::NotIconMovie));
    }

    #[test]
    fn many_classes_and_sprites_are_looked_up_once_each() {
        let mut parts = parts(&known_icons());
        for id in 1..=59_999u16 {
            parts.classes.push((id, "extra_4".to_owned()));
            parts.sprites.push((id, Vec::new()));
        }
        let movie = parts.movie();

        let started = Instant::now();
        assert!(read(&movie).is_ok());
        assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    }

    #[test]
    fn an_icon_that_shares_a_shape_with_any_sprite_is_left_out() {
        let mut parts = parts(&known_icons());
        parts.sprites.push((100, vec![place(1, 400)]));
        all_but_the_first(&parts.movie());
    }

    #[test]
    fn an_icon_placing_something_other_than_a_shape_is_left_out() {
        let mut parts = parts(&known_icons());
        parts.shapes.retain(|&shape| shape != 401);
        all_but_the_first(&parts.movie());
    }

    #[test]
    fn an_icon_whose_shape_is_defined_twice_is_left_out() {
        let mut parts = parts(&known_icons());
        parts.shapes.push(400);
        all_but_the_first(&parts.movie());
    }

    #[test]
    fn an_icon_with_a_mask_or_more_frames_is_left_out() {
        let mut masked = parts(&known_icons());
        masked.sprites[0].1[2] = mask(3, 402);
        all_but_the_first(&masked.movie());
        let mut moving = parts(&known_icons());
        moving.sprites[0].1.insert(2, tag(SHOW_FRAME, &[]));
        all_but_the_first(&moving.movie());
    }

    #[test]
    fn a_placement_that_cannot_be_read_leaves_the_movie_alone() {
        let mut parts = parts(&known_icons());
        parts
            .sprites
            .push((100, vec![tag(PLACE_OBJECT_3, &[0, 0, 1, 0])]));

        assert_eq!(read(&parts.movie()), Err(Refusal::Unreadable));
    }

    #[test]
    fn a_second_icon_with_a_number_is_left_out() {
        let mut icons = known_icons();
        icons.push((30, vec![1, 2]));
        assert_eq!(read(&icon_movie(&icons)), Ok(known_icons()));
    }

    #[test]
    fn every_key_of_the_stand_in_pad_has_a_label() {
        for control in ICONS.iter().flat_map(|(_, controls)| controls.iter()) {
            assert!(key_label(fallback_key(*control)).is_some(), "{control:?}");
        }
        assert_eq!(key_label(0x1B), Some("Esc"));
        assert_eq!(key_label(b'Q'), Some("Q"));
        assert_eq!(key_label(0x70), None);
        assert_eq!(key_label(VK_RETURN), Some("\u{21B5}"));
        assert_eq!(key_label(VK_BACK), Some("\u{232B}"));
        assert_eq!(controls(30), Some(&[PadControl::A][..]));
        assert_eq!(controls(31), Some(&[PadControl::B][..]));
        let all = all_labels();
        assert!(all.len() > 50 && all.contains(&"Shift") && all.contains(&"MW\u{2193}"), "{all:?}");
        assert_eq!(all.iter().filter(|l| **l == "Ctrl").count(), 1);
    }

    #[test]
    fn bound_keys_name_each_control_by_its_first_key_with_a_label() {
        let bound = vec![
            (PadControl::A, vec![0x70, 0x10, 0x0D]),
            (PadControl::RightTrigger, vec![0x01]),
            (PadControl::X, vec![0x20]),
            (PadControl::Y, vec![b'5']),
            (PadControl::B, vec![0x0E]),
        ];
        assert_eq!(labels_for(&bound, &[PadControl::A]), Some(vec!["Shift"]));
        assert_eq!(labels_for(&bound, &[PadControl::RightTrigger]), Some(vec!["LMB"]));
        assert_eq!(labels_for(&bound, &[PadControl::X, PadControl::Y]), Some(vec!["Space", "5"]));
        assert_eq!(labels_for(&bound, &[PadControl::B]), Some(vec!["MW\u{2191}"]));
        assert_eq!(labels_for(&bound, &[PadControl::RightStickUp]), None);
        let right = vec![(PadControl::Right, vec![b'E', 0x27]), (PadControl::Left, vec![0x25])];
        assert_eq!(labels_for(&right, &[PadControl::Right]), Some(vec!["E"]));
        let both = [PadControl::Left, PadControl::Right];
        assert_eq!(labels_for(&right, &both), Some(vec!["\u{2190}", "\u{2192}"]));
    }

    fn line(x: i32, y: i32) -> Edge {
        Edge::Line(Point { x, y })
    }

    #[test]
    fn one_character_is_centred_at_the_tallest_size() {
        assert_eq!(
            label("A", &squares("A")),
            Some(vec![Contour {
                start: Point { x: 320, y: 960 },
                edges: vec![
                    line(320, 320),
                    line(960, 320),
                    line(960, 960),
                    line(320, 960)
                ],
            }])
        );
    }

    #[test]
    fn a_long_label_is_one_row_inside_the_margin() {
        let contours = label("Space", &squares("Space")).unwrap();
        assert_eq!(contours.len(), 5);
        assert!(contours.iter().all(|contour| contour.start.y == contours[0].start.y));
        let across: Vec<i32> = contours.iter().flat_map(Contour::points).map(|p| p.x).collect();
        assert_eq!((across.iter().min(), across.iter().max()), (Some(&250), Some(&1030)));
    }

    #[test]
    fn a_label_with_a_character_without_a_glyph_is_not_drawn() {
        assert_eq!(label("AB", &squares("A")), None);
        assert_eq!(label("", &squares("A")), None);
    }

    #[test]
    fn a_class_name_gives_the_number_after_its_last_underscore() {
        assert_eq!(icon_number(b"icon_12"), Some(12));
        assert_eq!(icon_number(b"a_b_7"), Some(7));
        assert_eq!(icon_number(b"7"), None);
        assert_eq!(icon_number(b"icon_"), None);
        assert_eq!(icon_number(b"icon_1a"), None);
        assert_eq!(icon_number(b""), None);
        assert_eq!(icon_number(b"icon_99999999999"), None);
    }
}
