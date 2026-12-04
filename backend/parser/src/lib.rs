//! Provider wire-format handling that depends on nothing above it.
//!
//! Pure transformations from a provider's wire format into playlist items and
//! EPG entries. They sit below the repository because the repository parses
//! while it persists: leaving them in `processing` made the storage layer reach
//! up into the pipeline.
//!
//! The parsers here - `m3u_format`, hls, ics and xtream - are pure provider
//! wire-format handling. XMLTV and the remaining pipeline integration stay in
//! `processing::parser` until those references are resolved.

pub mod hls;
pub mod ics;
pub mod m3u_format;
pub mod xtream;
