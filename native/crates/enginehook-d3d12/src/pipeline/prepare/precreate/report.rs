//! What a pre-create walk did, and the names of what it left out.

/// What one walk did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub listed: usize,
    pub created: usize,
    /// Entries whose description another one of this walk had.
    pub present: usize,
    /// Entries the driver has compiled in an earlier walk ([`super::known`]): not
    /// asked for.
    pub known: usize,
    pub skipped: usize,
    /// Limited variants no draw asked for: not made
    /// ([`crate::pipeline::variant::variants::unasked`]).
    pub unasked: usize,
    /// The skipped entries by reason (the `SKIP_*` names).
    pub skipped_by: std::collections::BTreeMap<&'static str, usize>,
    /// Entries the driver refused in an earlier walk ([`super::refused`]): not
    /// asked again.
    pub refused_before: usize,
    /// The recipes whose description the driver refused in this one, or died in
    /// before it.
    pub(in crate::pipeline) refused: Vec<u128>,
    /// The recipes that failed twice for another reason, as a rule for lack of
    /// memory ([`super::unmade`]).
    pub(in crate::pipeline) unmade: Vec<u128>,
    /// Nothing was made: the driver starts a new cache with the next process
    /// ([`super::outlived`]).
    pub new_driver_cache: bool,
    /// The device was lost: what came after was not made.
    pub lost: bool,
    /// Derived records the list lacked ([`super::derive`]): walked (counted in
    /// the outcomes above) and listed.
    pub derived: usize,
}

/// Why the walk skipped an entry. The title's create of that pipeline then
/// compiles (or refuses) as it always does.
pub const SKIP_NO_ROOT: &str = "precreate-root-not-created";
pub const SKIP_STAGE_MISSING: &str = "precreate-stage-not-stored";
/// `E_INVALIDARG`: the description itself.
pub const SKIP_DRIVER: &str = "precreate-driver-refused";
/// The driver crashed or hung in it in an earlier walk ([`super::known`]).
pub const SKIP_DRIVER_DIED: &str = "precreate-driver-died";
/// Any other failure of the create, twice: asked again by the next launch
/// ([`super::unmade`]).
pub const SKIP_DRIVER_FAILED: &str = "precreate-driver-failed";
pub const SKIP_RECT_LIST: &str = "precreate-rect-list-stage";
pub const SKIP_SEMANTIC: &str = "precreate-semantic-name";
pub const SKIP_NO_DEVICE2: &str = "precreate-no-device2";
pub const SKIP_ROOT_ENTRY: &str = "precreate-root-entry";
/// A masked depth-only record whose pre-raster stage names no position row.
pub const SKIP_DEPTH_PIXEL: &str = "precreate-depth-pixel-row";
