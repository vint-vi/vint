use crate::error::{Error, Result, Step};

/// A named refusal at [`Step::AccelerationStructure`].
pub(super) fn refusal(shape: &'static str) -> Error {
    Error::Unsupported {
        step: Step::AccelerationStructure,
        shape,
    }
}

/// An acceleration-structure operation deliberately outside this increment.
///
/// Asking for one answers the named refusal; nothing is copied, serialized or
/// written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccelerationRefusal {
    /// Serialization to a byte buffer is not implemented.
    Serialization,
    /// Postbuild-info queries are not implemented.
    PostbuildInfo,
}

impl AccelerationRefusal {
    /// The refusal's stable name, lowercase with hyphens.
    pub const fn name(self) -> &'static str {
        match self {
            AccelerationRefusal::Serialization => "acceleration-serialization-unported",
            AccelerationRefusal::PostbuildInfo => "acceleration-postbuild-info-unported",
        }
    }

    /// The refusal as the backend's one error type.
    pub fn error(self) -> Error {
        refusal(self.name())
    }

    /// Answers this refusal as a [`Result`].
    pub fn refuse<T>(self) -> Result<T> {
        Err(self.error())
    }
}
