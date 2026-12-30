//! The one rule on an interface pipeline: can a draw of the title select this
//! program with this blend and depth state? Asked when the title's builder
//! requests a pipeline and again when one is about to be created.

use std::collections::HashMap;

use super::numbers::Use;

/// Blend states of the renderer, by index: 20 blends, the same 20 for
/// premultiplied colours, and "no colour written".
pub const BLENDS: usize = 41;
/// Depth states of the renderer, by depth mode.
pub const DEPTHS: usize = 10;
const NO_COLOUR: usize = 40;
/// The multiply blends, and the blend "off" the same call can leave.
const MULTIPLY: [usize; 4] = [3, 4, 23, 24];
const OFF: [usize; 2] = [0, 20];
/// The depth modes that write no colour, and the ones that do, as the engine
/// picks the blend (modes 5 and 9 are never set).
const WITHOUT_COLOUR: [usize; 4] = [2, 3, 4, 7];
const WITH_COLOUR: [usize; 3] = [1, 6, 8];
/// What the builder requests: only these states are judged.
const ASKED_BLENDS: [usize; 8] = [0, 1, 3, 8, 21, 36, 38, 40];
const ASKED_DEPTHS: [usize; 6] = [1, 2, 3, 4, 5, 6];

/// The renderer's state handles. Equal states share a handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct States {
    pub blend: [u16; BLENDS],
    pub depth: [u16; DEPTHS],
}

impl States {
    fn blend_is(&self, handle: u16, mut indices: impl Iterator<Item = usize>) -> bool {
        indices.any(|index| self.blend[index] == handle)
    }

    fn depth_is(&self, handle: u16, modes: &[usize]) -> bool {
        modes.iter().any(|&mode| self.depth[mode] == handle)
    }

    /// Whether no draw can select `blend` with `depth` for a program used so.
    /// A state the builder does not request is not judged.
    pub fn unselectable(&self, how: Use, blend: u16, depth: u16) -> bool {
        if how == Use::Never {
            return true;
        }
        if !self.blend_is(blend, ASKED_BLENDS.into_iter()) || !self.depth_is(depth, &ASKED_DEPTHS) {
            return false;
        }
        let colour = self.blend_is(
            blend,
            (0..NO_COLOUR).filter(|index| match how {
                Use::Multiply => MULTIPLY.contains(index) || OFF.contains(index),
                Use::Plain => !MULTIPLY.contains(index),
                _ => true,
            }),
        );
        let selectable = colour && self.depth_is(depth, &WITH_COLOUR)
            || self.blend[NO_COLOUR] == blend && self.depth_is(depth, &WITHOUT_COLOUR);
        !selectable
    }
}

/// Two programs of the title's table are one object with different numbers.
#[derive(Debug, PartialEq, Eq)]
pub struct Shared {
    pub had: u32,
}

/// The interface's programs and states, as the title's builder walks them.
#[derive(Default)]
pub struct Interface {
    selectable: HashMap<u32, Use>,
    /// The program's object: its number and use.
    programs: HashMap<usize, (u32, Use)>,
    states: Option<States>,
}

impl Interface {
    pub fn new() -> Self {
        Self { selectable: super::numbers::selectable(), ..Self::default() }
    }

    /// Notes that `number` is the program at `program`, drawn with `states`.
    /// A rebuild may bring another object for a number, or other handles.
    pub fn note(&mut self, program: usize, number: u32, states: States) -> Result<(), Shared> {
        self.states = Some(states);
        match self.programs.get(&program) {
            Some(&(had, _)) if had == number => return Ok(()),
            Some(&(had, _)) => return Err(Shared { had }),
            None => {}
        }
        self.programs.retain(|_, (known, _)| *known != number);
        let how = self.selectable.get(&number).copied().unwrap_or(Use::Never);
        self.programs.insert(program, (number, how));
        Ok(())
    }

    /// The program's number when no draw can select it with these states;
    /// `None` for one a draw can, and for a program that is not the
    /// interface's.
    pub fn left_out(&self, program: usize, blend: u16, depth: u16) -> Option<u32> {
        let &(number, how) = self.programs.get(&program)?;
        self.states?.unselectable(how, blend, depth).then_some(number)
    }
}
