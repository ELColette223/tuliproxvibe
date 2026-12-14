//! Resolved configuration model and shared utilities.
//!
//! `model` holds the runtime configuration and domain types; `utils` holds the
//! helpers that read, write and transform them. The two reference each other -
//! configured helpers need the configuration, and configuration resolution uses
//! the helpers - so they are one package rather than two joined by an interface
//! invented to keep a layer diagram.
//!
//! Nothing here names the API layer, a repository, or the playlist pipeline.

pub mod response_macros;

mod mixer_probe;
pub use mixer_probe::{
    MixerCandidateTestContext, MixerCandidateTestError, MixerCandidateTestResult, MixerEnrichedProbeResult,
    MixerFfprobeMetadata, MixerHttpProbe, MixerHttpProbeLimits, MixerHttpSampleUse, MixerProbeCache, MixerProbeError,
    MixerProbeKey, MixerProbeMeasurement, MixerProbeRedirectFailure, MixerProbeResult, MixerQosClass,
    MixerSharedCandidateTestContext, MixerSharedProbeCache, MixerTestCandidate,
};

pub mod mixer_qos_ranking;
pub mod model;
pub mod scripting;
pub mod utils;
