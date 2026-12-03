//! Provider failure classification for workspace errors.
use shared::error::{ErrorKind, TuliproxError};

/// What kind of failure a provider hit, independent of which error type carried it.
///
/// Ordered by how much attention it deserves: [`Self::Config`] is the most severe,
/// because it will not fix itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ProviderErrorKind {
    /// The provider or the network failed in a way that may not repeat. The only kind
    /// worth retrying verbatim.
    Transient,
    /// The provider answered, but not in a shape we can use. Retrying gets the same
    /// answer; the fix is a parser change or a different endpoint.
    Protocol,
    /// A limit we imposed was reached — a body cap, a page limit. Retrying hits it again;
    /// the fix is to raise the limit or fetch less.
    Capacity,
    /// The provider rejected our identity. The fix is a new session, not a retry.
    Auth,
    /// The input is misconfigured. Nothing at runtime will fix it.
    Config,
}

/// The serializable form carried on the event bus.
///
/// Exhaustive on purpose: a new [`ProviderErrorKind`] variant must decide what
/// it looks like to a subscriber rather than defaulting into one.
impl From<ProviderErrorKind> for shared::model::ProviderFailureKind {
    fn from(kind: ProviderErrorKind) -> Self {
        match kind {
            ProviderErrorKind::Transient => Self::Transient,
            ProviderErrorKind::Protocol => Self::Protocol,
            ProviderErrorKind::Capacity => Self::Capacity,
            ProviderErrorKind::Auth => Self::Auth,
            ProviderErrorKind::Config => Self::Config,
        }
    }
}

impl ProviderErrorKind {
    /// Whether repeating the same call could plausibly succeed.
    ///
    /// [`Self::Auth`] is deliberately excluded: it is recoverable, but by re-handshaking,
    /// which is a different call. Reporting it as retryable is how a client ends up
    /// hammering a portal with a token that portal has already refused.
    #[must_use]
    pub const fn is_retryable(self) -> bool { matches!(self, Self::Transient) }

    /// Whether this will still be true on the next scheduled refresh. Config problems
    /// need a human; the rest may not.
    #[must_use]
    pub const fn needs_operator(self) -> bool { matches!(self, Self::Config) }

    /// Classify a workspace error.
    #[must_use]
    pub fn of_tuliprox(error: &TuliproxError) -> Self { Self::of_error_kind(error.kind()) }

    /// Classify a [`shared::error::ErrorKind`].
    #[must_use]
    pub fn of_error_kind(kind: ErrorKind) -> Self {
        match kind {
            // Anything named `Config*` is a config problem; enumerated rather than
            // matched on the name so a renamed variant is a compile error, not a
            // silent reclassification.
            ErrorKind::Config
            | ErrorKind::ConfigApp
            | ErrorKind::ConfigCache
            | ErrorKind::ConfigBase
            | ErrorKind::ConfigApiProxy
            | ErrorKind::ConfigEpg
            | ErrorKind::ConfigHdhomerun
            | ErrorKind::ConfigInput
            | ErrorKind::ConfigIpCheck
            | ErrorKind::ConfigLibrary
            | ErrorKind::ConfigMetadataUpdate
            | ErrorKind::ConfigPanelApi
            | ErrorKind::ConfigProxy
            | ErrorKind::ConfigProxyType
            | ErrorKind::ConfigProxyUserStatus
            | ErrorKind::ConfigQosAggregation
            | ErrorKind::ConfigRateLimit
            | ErrorKind::ConfigReverseProxy
            | ErrorKind::ConfigSort
            | ErrorKind::ConfigSource
            | ErrorKind::ConfigStream
            | ErrorKind::ConfigStreamHistory
            | ErrorKind::ConfigRecording
            | ErrorKind::ConfigVideoDownload
            | ErrorKind::ConfigTarget
            | ErrorKind::ConfigWebUi
            | ErrorKind::TargetBouquet
            | ErrorKind::FailoverGroup
            | ErrorKind::UrlParse
            | ErrorKind::FilterParse
            | ErrorKind::RegexCompile => Self::Config,

            // The account was refused.
            ErrorKind::ProxyUser => Self::Auth,

            // Reached the provider, could not use the answer.
            ErrorKind::Parse | ErrorKind::Mapper | ErrorKind::ApiXtream | ErrorKind::Probe => Self::Protocol,

            // Storage and network trouble: worth another attempt.
            ErrorKind::Io
            | ErrorKind::Download
            | ErrorKind::ProviderConnection
            | ErrorKind::Server
            | ErrorKind::Task
            | ErrorKind::Crypto
            | ErrorKind::Errors
            | ErrorKind::Repository
            | ErrorKind::RepositoryEpg
            | ErrorKind::RepositoryXtream
            | ErrorKind::RepositoryM3u
            | ErrorKind::RepositoryLibrary
            | ErrorKind::RepositoryStorage
            | ErrorKind::RepositoryNetwork
            | ErrorKind::RepositoryPlaylist
            | ErrorKind::RepositoryTrakt
            // A plugin under `fail_mode: abort-target` refused the target. The
            // provider is not at fault, and the next run is the right retry.
            | ErrorKind::Plugin => Self::Transient,
        }
    }

    /// The kind that most deserves attention out of `errors`, or `None` when there are
    /// none. Used to decide what a partly-failed fetch means for the input as a whole.
    #[must_use]
    pub fn worst_of<'a>(errors: impl IntoIterator<Item = &'a TuliproxError>) -> Option<Self> {
        errors.into_iter().map(Self::of_tuliprox).max()
    }
}

#[cfg(test)]
mod tests {
    use super::ProviderErrorKind;
    use shared::error::TuliproxError;

    #[test]
    fn only_transient_failures_are_worth_repeating() {
        assert!(ProviderErrorKind::Transient.is_retryable());
        for kind in [
            ProviderErrorKind::Auth,
            ProviderErrorKind::Protocol,
            ProviderErrorKind::Capacity,
            ProviderErrorKind::Config,
        ] {
            assert!(!kind.is_retryable(), "{kind:?} must not be retried verbatim");
        }
    }

    #[test]
    fn a_config_problem_is_the_one_that_needs_a_human() {
        assert!(ProviderErrorKind::Config.needs_operator());
        assert!(!ProviderErrorKind::Transient.needs_operator());
    }

    #[test]
    fn workspace_errors_classify_by_category() {
        assert_eq!(
            ProviderErrorKind::of_tuliprox(&TuliproxError::ConfigInput("bad url".to_string())),
            ProviderErrorKind::Config
        );
        assert_eq!(
            ProviderErrorKind::of_tuliprox(&TuliproxError::Download("timeout".to_string())),
            ProviderErrorKind::Transient
        );
        assert_eq!(
            ProviderErrorKind::of_tuliprox(&TuliproxError::Parse("bad json".to_string())),
            ProviderErrorKind::Protocol
        );
    }

    /// The point of ordering the enum: a fetch that hit one blip and one bad config must
    /// be judged on the config problem.
    #[test]
    fn the_worst_failure_in_a_batch_decides() {
        let errors = vec![
            TuliproxError::Download("timeout".to_string()),
            TuliproxError::ConfigInput("bad url".to_string()),
            TuliproxError::Download("timeout".to_string()),
        ];
        assert_eq!(ProviderErrorKind::worst_of(&errors), Some(ProviderErrorKind::Config));
        assert_eq!(ProviderErrorKind::worst_of(&[]), None);
    }
}
