//! What the engine makes with one level is read at level 0.
//!
//! The console's program leaves the level to the quad. D3D12 has another quad,
//! so the writer makes slopes for each of these samples, and they choose between
//! one level and itself: the picture is the same, the work is not.
//!
//! The form alone does not say it: how many levels a view has is the engine's
//! word, and the number of a view in the file of its program is another view in
//! another file. So the row is for the programs whose views were followed to
//! where the engine makes them, and no other gets it.

use enginehook_decompiler::clean::{Access, Class, Clean, Level, What};

/// The numbers of the views in the file of these programs: the scene's depth
/// at the fog's size, and the colour and the cover of the rebuilt fog.
const VIEWS: [u32; 3] = [338, 340, 341];
/// In how many places each is sampled.
pub(crate) const PLACES: usize = 14;

/// The view that `a` samples by the quad's level, where it is one of them.
fn view(p: &Clean, a: &Access) -> Option<u32> {
    let r = &p.resources[a.on?.resource.0 as usize];
    let register = r.register.filter(|n| r.class == Class::Read && VIEWS.contains(n))?;
    matches!(a.what, What::Sample { how, .. } if how.level == Level::Implicit).then_some(register)
}

pub(crate) fn at_level_0(p: &mut Clean) -> bool {
    let found: Vec<_> = p.accesses.iter().zip(0..).filter_map(|(a, n)| Some((view(p, a)?, n))).collect();
    if !VIEWS.iter().all(|v| found.iter().filter(|f| f.0 == *v).count() == PLACES) {
        return false;
    }
    for (_, n) in found {
        if let What::Sample { how, .. } = &mut p.accesses[n].what {
            how.level = Level::Zero;
        }
    }
    true
}
