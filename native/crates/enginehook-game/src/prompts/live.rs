// VINT, 2026-12-30. Redraw the original icon classes for a pinned PlayStation layout.
//! The icon movie as the title gets it: its own pictures, the pad pictures
//! of the other maker, one label for every key, and a live icon for each
//! button that shows whichever of them is right at the moment.
//!
//! Every prompt of the title makes its picture by looking a class up by its
//! name and keeps the object for as long as the prompt is shown. The lookup
//! is answered with a live icon ([`super::shown`]), of which there is one for
//! each of [`Meant`]. Once a frame the icon looks up one name, [`STATE`]; only
//! when the answer is another class than before does it ask what to show in
//! each of its places.

use std::collections::{BTreeMap, HashMap, HashSet};

use enginehook_formats::abc::{Abc, Body, Code, SPRITE_ASSET_ANCESTRY};
use enginehook_formats::gfx::{self, Movie, NewSprite, ShapeBody};
use enginehook_keys::bindings::Meant;

use super::shown::PadPictures;
use super::{
    BLACK, Glyph, Icons, Point, Refusal, WHITE, all_labels, cap, controls, label, mouse, playstation, read_icons,
};

/// The start of the name of each icon class of the title's movie; the icon's
/// number follows.
pub(super) const TITLES_OWN: &str = "platform_xbsx.input_icons.Main_Button_";
/// All names of ours start with this.
pub(super) const OURS: &str = "enginehook_icons.";
/// Looked up once a frame by every live icon.
pub(super) const STATE: &str = "Now";
/// How many classes [`STATE`] is answered with in turn: a picture that
/// changed so often between two frames of one icon would not be noticed.
pub(super) const STATES: usize = 8;
/// The most places a live icon has: the whole cell, then one for each key.
pub(super) const PLACES: usize = 5;

pub(super) fn titles_name(number: u32) -> String {
    format!("{TITLES_OWN}{number}")
}

/// The live icon of the title's icon `number`, with the keys of `meant`. One
/// control is on one button: only the icons of one have a class for it.
pub(super) fn live_name(number: u32, meant: Meant) -> String {
    format!("{OURS}Live_{number}_{}", meant as usize)
}

pub(super) fn pad_name(number: u32) -> String {
    format!("{OURS}Pad_{number}")
}

pub(super) fn key_name(label: usize) -> String {
    format!("{OURS}Key_{label}")
}

/// The label again, for the upper places of an icon of four when the lower
/// ones are empty: it stands in the middle of the cell's height.
pub(super) fn middle_name(label: usize) -> String {
    format!("{OURS}Middle_{label}")
}

pub(super) fn state_name(state: usize) -> String {
    format!("{OURS}State_{state}")
}

pub(super) const CAP: &str = "enginehook_icons.Cap";
/// The cap with a mouse on it.
pub(super) const MOUSE: &str = "enginehook_icons.Mouse";
pub(super) const NOTHING: &str = "enginehook_icons.Nothing";

/// What a live icon looks up for its place `place`; only [`super::shown`]
/// knows these names, no class has them.
fn place_name(number: u32, meant: Meant) -> String {
    format!("{OURS}Place_{number}_{}_", meant as usize)
}

/// The number, whose keys, and the place of a name of [`place_name`], without
/// [`OURS`].
pub(super) fn asked_place(name: &str) -> Option<[usize; 3]> {
    let mut parts = name.strip_prefix("Place_")?.split('_').map(|part| part.parse().ok());
    let asked = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(asked)
}

/// A movie to serve and what is in it.
#[derive(Debug)]
pub(super) struct Made {
    pub(super) movie: Vec<u8>,
    pub(super) has: Has,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Has {
    /// The icons with a live class.
    pub(super) live: Vec<u32>,
    /// Those of them with a picture of the other pad.
    pub(super) pad: Vec<u32>,
    /// The labels, by the number of their class.
    pub(super) labels: Vec<&'static str>,
}

/// Fixed pad art or the title's icon movie with live switching.
pub(super) fn make(
    original: &[u8],
    glyph: &dyn Fn(char) -> Option<Glyph>,
    pad: PadPictures,
) -> Result<Made, Refusal> {
    let Icons { movie, icons } = read_icons(original)?;
    let named: HashSet<&[u8]> = movie.classes().ok_or(Refusal::Unreadable)?.into_iter().map(|(_, name)| name).collect();
    let live: Vec<u32> = icons
        .iter()
        .map(|&(number, _)| number)
        .filter(|&number| named.contains(titles_name(number).as_bytes()))
        .collect();
    if live.is_empty() {
        return Err(Refusal::NothingDrawn);
    }
    if pad == PadPictures::PlayStation {
        // Replace the verified sprites in place so direct references and
        // class lookups both see the fixed artwork.
        return Ok(Made { movie: playstation::playstation(original, glyph)?, has: Has::default() });
    }
    // Fill style 0 is what the title's own shapes have.
    let white = || gfx::shape(0, WHITE, &[cap()]).ok_or(Refusal::Unreadable);
    let drawn = gfx::shape(0, BLACK, &mouse()).ok_or(Refusal::Unreadable)?;
    let mut sprites = vec![
        NewSprite { class: CAP.into(), shapes: vec![white()?] },
        NewSprite { class: MOUSE.into(), shapes: vec![white()?, drawn] },
    ];
    let mut has = Has { live, ..Has::default() };
    let mut glyphs: HashMap<char, Glyph> = HashMap::new();
    for text in all_labels() {
        for character in text.chars() {
            if !glyphs.contains_key(&character)
                && let Some(found) = glyph(character)
            {
                glyphs.insert(character, found);
            }
        }
        let Some(contours) = label(text, &glyphs) else { continue };
        let lower: Vec<_> = contours.iter().map(|c| c.map(|Point { x, y }| Point { x, y: y + MIDDLE_TWIPS })).collect();
        let (Some(shape), Some(middle)) = (gfx::shape(0, BLACK, &contours), gfx::shape(0, BLACK, &lower)) else {
            continue;
        };
        sprites.push(NewSprite { class: key_name(has.labels.len()).into(), shapes: vec![shape] });
        sprites.push(NewSprite { class: middle_name(has.labels.len()).into(), shapes: vec![middle] });
        has.labels.push(text);
    }
    if pad == PadPictures::Active {
        for (number, shapes) in pad_pictures(original, &movie, &icons, glyph)? {
            if has.live.contains(&number) {
                sprites.push(NewSprite { class: pad_name(number).into(), shapes });
                has.pad.push(number);
            }
        }
    }
    let mut abc = Abc::new();
    for sprite in &sprites {
        abc.sprite_asset(&sprite.class).ok_or(Refusal::Unreadable)?;
    }
    live_icons(&mut abc, &has.live).ok_or(Refusal::Unreadable)?;
    let abc = abc.do_abc().ok_or(Refusal::Unreadable)?;
    let movie = movie.with_sprites(&sprites, &abc).ok_or(Refusal::Unreadable)?;
    Ok(Made { movie, has })
}

/// The shapes of each icon that has another picture on a PlayStation pad.
fn pad_pictures(
    original: &[u8],
    movie: &Movie,
    icons: &[(u32, Vec<u16>)],
    glyph: &dyn Fn(char) -> Option<Glyph>,
) -> Result<BTreeMap<u32, Vec<ShapeBody>>, Refusal> {
    let redrawn = playstation::playstation(original, glyph)?;
    let redrawn = Movie::parse(&redrawn).ok_or(Refusal::Unreadable)?;
    let mut found = BTreeMap::new();
    for (number, shapes) in icons {
        if shapes.iter().any(|&id| redrawn.shape_body(id) != movie.shape_body(id)) {
            let bodies: Option<Vec<ShapeBody>> = shapes.iter().map(|&id| redrawn.shape_body(id)).collect();
            found.insert(*number, bodies.ok_or(Refusal::Unreadable)?);
        }
    }
    Ok(found)
}

/// Where the label of each key goes, in pixels of the cell, at half size;
/// `None`: one key, as it was drawn. Two keys are side by side, four in the
/// order of [`super::ICONS`] in two rows.
fn corners(keys: usize) -> Option<&'static [(u8, u8)]> {
    match keys {
        2 => Some(&[(6, 16), (26, 16)]),
        4 => Some(&[(6, 6), (26, 6), (6, 26), (26, 26)]),
        _ => None,
    }
}

/// From the upper row of [`corners`] to the row of two keys: 10 pixels, at half
/// size, of 20 twips.
const MIDDLE_TWIPS: i32 = 10 * 2 * 20;

fn no_code() -> Body {
    Body { parameters: 0, max_stack: 1, locals: 1, code: Code::new().getlocal(0).pushscope().getlocal(0).constructsuper(0).returnvoid() }
}

/// The classes that have no picture of their own: the states, the empty
/// picture, and the live icons with one base for each number of keys.
fn live_icons(abc: &mut Abc, numbers: &[u32]) -> Option<()> {
    let object = abc.ancestry(&SPRITE_ASSET_ANCESTRY[..1]);
    let sprite = abc.ancestry(&SPRITE_ASSET_ANCESTRY[..6]);
    for state in 0..STATES {
        let name = abc.class_name(state_name(state).as_bytes())?;
        abc.class(name, &object, no_code(), &[], Vec::new())?;
    }
    let nothing = abc.class_name(NOTHING.as_bytes())?;
    abc.class(nothing, &sprite, no_code(), &[], Vec::new())?;
    let mut bases: BTreeMap<usize, Vec<u32>> = BTreeMap::new();
    for &number in numbers {
        bases.entry(controls(number)?.len()).or_default().push(number);
    }
    for (keys, numbers) in bases {
        let base = abc.class_name(format!("{OURS}Icon{keys}").as_bytes())?;
        base_icon(abc, base, &sprite, nothing, keys)?;
        let mut ancestry = sprite.clone();
        ancestry.push(base);
        let all = numbers.into_iter().flat_map(|number| Meant::ALL.map(|meant| (number, meant)));
        for (number, meant) in all.filter(|(_, meant)| keys == 1 || !meant.one_control()) {
            let name = abc.class_name(live_name(number, meant).as_bytes())?;
            let places = abc.string(place_name(number, meant).as_bytes());
            let code = Code::new().getlocal(0).pushscope().getlocal(0).pushstring(places).constructsuper(1).returnvoid();
            abc.class(name, &ancestry, Body { parameters: 0, max_stack: 2, locals: 1, code }, &[], Vec::new())?;
        }
    }
    Some(())
}

/// The class of the icons with `keys` keys: a box for each place, with one
/// picture in it, and [`STATE`] looked up on every frame.
fn base_icon(abc: &mut Abc, base: u32, sprite: &[u32], nothing: u32, keys: usize) -> Option<()> {
    let boxes: Vec<u32> = (0..=keys).map(|n| abc.qname(b"", format!("ehBox{n}").as_bytes())).collect();
    let own = |abc: &mut Abc, name: &str| abc.qname(b"", name.as_bytes());
    let (places, state, frame) = (own(abc, "ehPlaces"), own(abc, "ehState"), own(abc, "ehFrame"));
    let (add, remove, listen) = (own(abc, "addChild"), own(abc, "removeChildAt"), own(abc, "addEventListener"));
    let (x, y, scale_x, scale_y) = (own(abc, "x"), own(abc, "y"), own(abc, "scaleX"), own(abc, "scaleY"));
    let (here, definition) = (own(abc, "currentDomain"), own(abc, "getDefinition"));
    let domain = abc.qname(b"flash.system", b"ApplicationDomain");
    let enter_frame = abc.string(b"enterFrame");
    let asked_state = abc.string(format!("{OURS}{STATE}").as_bytes());
    let box_class = *sprite.last()?;

    // constructor(places): the boxes, each with an empty picture; then the
    // frame handler, now and on every frame. The listener is a weak one: it
    // does not keep the icon alive.
    let mut code = Code::new().getlocal(0).pushscope().getlocal(0).constructsuper(0);
    code = code.getlocal(0).getlocal(1).setproperty(places);
    for (n, &one) in boxes.iter().enumerate() {
        code = code.getlocal(0).getlex(box_class).construct(0).setproperty(one);
        code = code.getlocal(0).getproperty(one).getlex(nothing).construct(0).callpropvoid(add, 1);
        if let Some(&(left, top)) = n.checked_sub(1).and_then(|key| corners(keys)?.get(key)) {
            code = code.getlocal(0).getproperty(one).pushbyte(left).setproperty(x);
            code = code.getlocal(0).getproperty(one).pushbyte(top).setproperty(y);
            for scale in [scale_x, scale_y] {
                code = code.getlocal(0).getproperty(one).pushbyte(1).pushbyte(2).divide().setproperty(scale);
            }
        }
        code = code.getlocal(0).getlocal(0).getproperty(one).callpropvoid(add, 1);
    }
    code = code.getlocal(0).pushstring(enter_frame).getlocal(0).getproperty(frame);
    code = code.pushfalse().pushbyte(0).pushtrue().callpropvoid(listen, 5);
    code = code.getlocal(0).pushnull().callpropvoid(frame, 1).returnvoid();
    let constructor = Body { parameters: 1, max_stack: 6, locals: 2, code };

    // ehFrame(event): nothing while the state is the one last seen; else
    // another picture in every box.
    let mut code = Code::new().getlocal(0).pushscope();
    code = code.getlex(domain).getproperty(here).pushstring(asked_state).callproperty(definition, 1).setlocal(2);
    code = code.getlocal(2).getlocal(0).getproperty(state).strictequals().return_if();
    code = code.getlocal(0).getlocal(2).setproperty(state);
    for (n, &one) in boxes.iter().enumerate() {
        let n = abc.string(n.to_string().as_bytes());
        code = code.getlocal(0).getproperty(one).pushbyte(0).callpropvoid(remove, 1);
        code = code.getlocal(0).getproperty(one).getlex(domain).getproperty(here);
        code = code.getlocal(0).getproperty(places).pushstring(n).add().callproperty(definition, 1);
        code = code.construct(0).callpropvoid(add, 1);
    }
    let on_frame = Body { parameters: 1, max_stack: 4, locals: 3, code: code.returnvoid() };
    let mut slots = boxes;
    slots.extend([places, state]);
    abc.class(base, sprite, constructor, &slots, vec![(frame, on_frame)])
}

#[cfg(test)]
mod tests;
