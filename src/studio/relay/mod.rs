//! Reviewed, one-shot cross-agent transfers. Keep working session handles private.
use super::*;
mod compose;
mod handoff;
pub(super) use handoff::Handoff;
