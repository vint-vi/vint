//! What a pad can do beyond buttons, sticks and two grip motors. Whoever
//! wants to know asks this, never the pad's make or product number.

/// What the pad in a slot can do. An empty slot can do nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Can {
    /// It has a light whose colour can be set.
    pub light: bool,
    /// Its triggers can push back, give way and shake by zone.
    pub trigger_effects: bool,
    /// Its triggers may have a motor each, which can only shake. Whether
    /// the pad really has them is known once one is to run.
    pub trigger_motors: bool,
}
