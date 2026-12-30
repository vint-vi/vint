//! What names a pipeline: the recipe the engine asked for, and which of its
//! forms the backend made.
//!
//! A [`Recipe`] is written once, by the seam that decodes the engine's create:
//! the root signature's id, each stage's program id, the state. It holds
//! nothing of the host (no card, no driver, no translated shader), so it is
//! known before a file is read. A backend makes up to four pipelines of one
//! recipe ([`Form`]); a [`PipelineKey`] names one of them.
//!
//! The key is a hash. Whoever keeps pipelines by key keeps the recipe beside
//! them and compares it: two recipes under one key are a collision, never one
//! pipeline.

use std::sync::Arc;

/// Which pipeline of a recipe.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum Form {
    /// What the engine asked for.
    #[default]
    Base = 0,
    /// Draws only the pixels a quad mask names.
    Masked = 1,
    /// Draws at most the mesh groups its draw's record counts.
    Limited = 2,
    /// Both.
    LimitedMasked = 3,
}

impl Form {
    /// The form of a pipeline that is `masked`, `limited`, both or neither.
    pub const fn of(masked: bool, limited: bool) -> Self {
        match (masked, limited) {
            (false, false) => Form::Base,
            (true, false) => Form::Masked,
            (false, true) => Form::Limited,
            (true, true) => Form::LimitedMasked,
        }
    }

    /// Whether it draws only the pixels of a quad mask.
    pub const fn masked(self) -> bool {
        matches!(self, Form::Masked | Form::LimitedMasked)
    }

    /// Whether it draws at most the groups its record counts.
    pub const fn limited(self) -> bool {
        matches!(self, Form::Limited | Form::LimitedMasked)
    }
}

/// The name of one pipeline: 128 bits of its recipe and its form.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PipelineKey(pub u128);

impl std::fmt::Display for PipelineKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:032x}", self.0)
    }
}

/// What the engine asked for, as bytes two equal requests share. A clone
/// shares them.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Recipe(Arc<[u8]>);

impl Recipe {
    /// The key of its pipeline in `form`.
    pub fn key(&self, form: Form) -> PipelineKey {
        PipelineKey(xxhash_rust::xxh3::xxh3_128_with_seed(&self.0, form as u64))
    }

    /// What was written, to keep in a file. [`Recipe::from_bytes`] gives the
    /// same recipe again, with the same keys.
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }

    /// The recipe whose [`Recipe::bytes`] these are. Whether they say anything
    /// is seen by reading them ([`Recipe::read`]).
    pub fn from_bytes(bytes: &[u8]) -> Self {
        Self(bytes.into())
    }

    /// Its kind and its root signature, and a reader of the rest. `None`: too
    /// short to be a recipe.
    pub fn read(&self) -> Option<(u8, u128, RecipeReader<'_>)> {
        let mut reader = RecipeReader(&self.0);
        let kind = reader.byte()?;
        let root = u128::from_le_bytes(reader.take(16)?.try_into().ok()?);
        Some((kind, root, reader))
    }

    /// The bytes it takes.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether nothing was written to it.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Writes a [`Recipe`]. Every value is written so that its end is known from
/// its bytes, so two different sequences of values never give the same bytes.
#[derive(Debug)]
pub struct RecipeWriter(Vec<u8>);

impl RecipeWriter {
    /// A recipe of the pipeline kind `kind` on the root signature `root`.
    pub fn new(kind: u8, root: u128) -> Self {
        let mut bytes = Vec::with_capacity(256);
        bytes.push(kind);
        bytes.extend_from_slice(&root.to_le_bytes());
        Self(bytes)
    }

    /// The stage in `slot`: the program `id`, which is of the kind `source`
    /// (the engine's program or one of the host's).
    pub fn stage(&mut self, slot: u8, source: u8, id: &[u8; 32]) {
        self.0.extend_from_slice(&[slot, source]);
        self.0.extend_from_slice(id);
    }

    /// One number, in one byte when it is under 128 (most state is).
    pub fn number(&mut self, mut value: u32) {
        while value >= 0x80 {
            self.0.push(value as u8 | 0x80);
            value >>= 7;
        }
        self.0.push(value as u8);
    }

    /// One signed number.
    pub fn signed(&mut self, value: i32) {
        self.number(((value << 1) ^ (value >> 31)) as u32);
    }

    /// One text, with its length.
    pub fn text(&mut self, text: &[u8]) {
        self.number(text.len() as u32);
        self.0.extend_from_slice(text);
    }

    /// The recipe written so far.
    pub fn finish(self) -> Recipe {
        Recipe(self.0.into())
    }
}

/// Reads a [`Recipe`] in the order it was written. Each answer is `None` when
/// the bytes are not what a [`RecipeWriter`] writes there; one value has one
/// spelling, so what is read and written again gives the same bytes.
#[derive(Clone, Debug)]
pub struct RecipeReader<'a>(&'a [u8]);

impl<'a> RecipeReader<'a> {
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(taken)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|byte| byte[0])
    }

    /// The slot, the source kind and the id of a stage.
    pub fn stage(&mut self) -> Option<(u8, u8, [u8; 32])> {
        Some((self.byte()?, self.byte()?, self.take(32)?.try_into().ok()?))
    }

    /// One number.
    pub fn number(&mut self) -> Option<u32> {
        let mut value = 0u64;
        for shift in (0..35).step_by(7) {
            let byte = self.byte()?;
            value |= u64::from(byte & 0x7F) << shift;
            if byte < 0x80 {
                // A last byte of zero would be a second spelling.
                return if byte == 0 && shift > 0 { None } else { u32::try_from(value).ok() };
            }
        }
        None
    }

    /// One signed number.
    pub fn signed(&mut self) -> Option<i32> {
        let value = self.number()?;
        Some((value >> 1) as i32 ^ -((value & 1) as i32))
    }

    /// One text.
    pub fn text(&mut self) -> Option<&'a [u8]> {
        let len = self.number()?;
        self.take(len as usize)
    }

    /// Whether all of it was read.
    pub fn at_end(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recipe(write: impl FnOnce(&mut RecipeWriter)) -> Recipe {
        let mut writer = RecipeWriter::new(1, 7);
        write(&mut writer);
        writer.finish()
    }

    #[test]
    fn each_form_of_a_recipe_has_a_key_of_its_own() {
        let one = recipe(|w| w.number(5));
        let mut keys: Vec<PipelineKey> = [(false, false), (true, false), (false, true), (true, true)].map(|(m, l)| {
            let form = Form::of(m, l);
            assert_eq!((form.masked(), form.limited()), (m, l));
            one.key(form)
        }).to_vec();
        assert_eq!(keys[0], recipe(|w| w.number(5)).key(Form::Base), "equal requests, equal key");
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), 4);
    }

    #[test]
    fn what_was_written_can_be_told_from_the_bytes() {
        let numbers = [0, 1, 0x7F, 0x80, 0x3FFF, 0x4000, u32::MAX - 1, u32::MAX];
        let mut seen = std::collections::HashSet::new();
        for a in numbers {
            for b in numbers {
                assert!(seen.insert(recipe(|w| {
                    w.number(a);
                    w.number(b);
                })), "{a} {b}");
            }
        }
        for value in [0, 1, -1, 63, -64, i32::MAX, i32::MIN] {
            let bytes = recipe(|w| w.signed(value));
            assert!(value.unsigned_abs() > 64 || bytes.len() == 18);
        }
        assert_ne!(recipe(|w| w.signed(1)), recipe(|w| w.signed(-1)));
        // Where one text ends and the next begins is part of it.
        let texts = |a: &[u8], b: &[u8]| recipe(|w| {
            w.text(a);
            w.text(b);
        });
        assert_ne!(texts(b"AB", b"C"), texts(b"A", b"BC"));
    }

    #[test]
    fn what_was_written_is_read_back() {
        let numbers = [0, 1, 0x7F, 0x80, 0x3FFF, 0x4000, u32::MAX - 1, u32::MAX];
        let signed = [0, 1, -1, 63, -64, i32::MAX, i32::MIN];
        let written = recipe(|w| {
            w.stage(3, 2, &[9; 32]);
            numbers.into_iter().for_each(|value| w.number(value));
            signed.into_iter().for_each(|value| w.signed(value));
            w.text(b"");
            w.text(&[b'x'; 200]);
        });
        let kept = Recipe::from_bytes(written.bytes());
        assert_eq!((&kept, kept.key(Form::Masked)), (&written, written.key(Form::Masked)));
        let (kind, root, mut r) = kept.read().unwrap();
        assert_eq!((kind, root, r.stage()), (1, 7, Some((3, 2, [9; 32]))));
        assert_eq!(numbers.map(|_| r.number().unwrap()), numbers);
        assert_eq!(signed.map(|_| r.signed().unwrap()), signed);
        assert_eq!((r.text(), r.at_end()), (Some(&b""[..]), false));
        assert_eq!((r.text(), r.at_end()), (Some(&[b'x'; 200][..]), true));
        assert_eq!((r.number(), r.text(), r.stage()), (None, None, None), "nothing after the end");
    }

    #[test]
    fn bytes_no_writer_gives_are_refused() {
        assert!(Recipe::from_bytes(&[1; 16]).read().is_none(), "no whole root");
        let rest = |tail: &[u8]| {
            let mut bytes = vec![0; 17];
            bytes.extend_from_slice(tail);
            Recipe::from_bytes(&bytes)
        };
        let number = |tail: &[u8]| rest(tail).read().unwrap().2.number();
        assert_eq!(number(&[0x80, 0x01]), Some(0x80));
        assert_eq!(number(&[0x80]), None, "cut");
        assert_eq!(number(&[0x81, 0x00]), None, "a second spelling of one");
        assert_eq!(number(&[0xFF, 0xFF, 0xFF, 0xFF, 0x1F]), None, "over 32 bits");
        assert_eq!(number(&[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x01]), None, "too long");
        assert_eq!(rest(&[5, b'a']).read().unwrap().2.text(), None, "a text longer than the rest");
    }

    #[test]
    fn the_kind_the_root_and_each_stage_are_part_of_it() {
        let base = recipe(|w| w.stage(0, 1, &[3; 32]));
        assert_ne!(base, recipe(|w| w.stage(1, 1, &[3; 32])));
        assert_ne!(base, recipe(|w| w.stage(0, 2, &[3; 32])));
        assert_ne!(base, recipe(|w| w.stage(0, 1, &[4; 32])));
        for (kind, root) in [(2, 7), (1, 8)] {
            let mut other = RecipeWriter::new(kind, root);
            other.stage(0, 1, &[3; 32]);
            assert_ne!(base, other.finish());
        }
    }
}
