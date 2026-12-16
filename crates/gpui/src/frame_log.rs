#![allow(missing_docs)]

//! Frame log stub.
//!
//! Upstream gpui has no ring buffer of per-frame marks, so the marks the
//! animation-slot and partial-redraw code raises are accepted and dropped here.
//! Swapping this for a real log later touches one file.

/// Records that a named stage of the frame happened. A no-op in this stub.
pub fn mark(_name: &str) {}
