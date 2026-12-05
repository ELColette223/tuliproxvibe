use shared::defaults::default_probe_user_priority;
use std::{net::SocketAddr, sync::Arc};
use tokio_util::sync::CancellationToken;
use tuliprox_core::model::{ConfigInput, ProviderAllocation, ProviderConfig};
use tuliprox_session::{ActiveProviderManager, ConnectionKind, ManagedProviderHandle};

#[cfg(test)]
mod tests;

/// Failure to reserve a free Mixer probe slot for the supplied input snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum MixerProbeAdmissionError {
    #[error("no provider slot available for the Mixer probe")]
    Unavailable,
    #[error("allocated provider account does not match the Mixer input snapshot")]
    ProviderMismatch,
    #[error("Mixer input is disabled or has no eligible provider account")]
    IneligibleInput,
}

/// Owns one provider allocation and releases it on drop. A higher priority
/// operation can cancel this allocation before then. No provider stream is
/// opened by admission, but the lineup can emit its ordinary provider events.
///
/// Transport callers must honor cancellation and keep this guard through cleanup.
/// Register manager-visible completion before relying on drain-before-reuse;
/// this guard alone does not register a body owner. Do not log the account.
pub struct MixerProbeAdmission {
    _allocation: ManagedProviderHandle,
    provider: Arc<ProviderConfig>,
    cancel_token: CancellationToken,
}

impl MixerProbeAdmission {
    /// Reserve free capacity without grace, preemption or a playback lease. Fail closed if the
    /// selected account is not in the supplied root input snapshot; do not retry another account.
    pub fn acquire(
        manager: &Arc<ActiveProviderManager>,
        input: &ConfigInput,
    ) -> Result<Self, MixerProbeAdmissionError> {
        if !input.enabled || input.playlist_account().is_none() {
            return Err(MixerProbeAdmissionError::IneligibleInput);
        }

        let addr = SocketAddr::from(([127, 0, 0, 1], 0));
        let handle = manager
            .try_acquire_connection_no_preempt(
                &input.name,
                false,
                &addr,
                default_probe_user_priority(),
                ConnectionKind::Normal,
                None,
            )
            .ok_or(MixerProbeAdmissionError::Unavailable)?;
        // Arm cleanup before validating the allocation against the caller's snapshot.
        let allocation = ManagedProviderHandle::new(Arc::clone(manager), handle);
        let handle = allocation.handle().ok_or(MixerProbeAdmissionError::Unavailable)?;
        let ProviderAllocation::Available(provider) = &handle.allocation else {
            return Err(MixerProbeAdmissionError::Unavailable);
        };
        let identity = provider.account_identity();
        if !input
            .playlist_accounts()
            .any(|account| account.name == provider.name && account.account_identity() == identity)
        {
            return Err(MixerProbeAdmissionError::ProviderMismatch);
        }

        let provider = Arc::clone(provider);
        let cancel_token = handle.cancel_token.clone().ok_or(MixerProbeAdmissionError::Unavailable)?;
        Ok(Self { _allocation: allocation, provider, cancel_token })
    }

    /// The actual allocated root or alias account, not a global name lookup.
    pub fn provider(&self) -> &ProviderConfig { &self.provider }

    /// Cancellation token of the underlying allocation.
    pub fn cancel_token(&self) -> &CancellationToken { &self.cancel_token }

    /// Register the transport before I/O. Drop the returned guard only after all
    /// local reads have been dropped, and before dropping this admission.
    #[must_use]
    pub fn register_transport(&self) -> Option<tokio_util::sync::DropGuard> {
        let token = self._allocation.handle()?.completion_token.clone()?;
        self._allocation.register_completion_guarded_body_owner().then(|| token.drop_guard())
    }
}
