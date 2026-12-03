pub use shared::model::InputUpdateCapabilities;
use shared::model::{ConfigInputDto, InputRefreshPolicy};

/// Presentation adapters for the shared capability contract, without provider decisions.
pub trait InputUpdateCapabilitiesExt {
    fn for_input(input: &ConfigInputDto) -> Self;
    fn description_key(self, policy: InputRefreshPolicy) -> &'static str;
}

impl InputUpdateCapabilitiesExt for InputUpdateCapabilities {
    fn for_input(input: &ConfigInputDto) -> Self { Self::for_input_type(input.input_type, input.enabled) }

    fn description_key(self, policy: InputRefreshPolicy) -> &'static str {
        match self {
            Self::Manual { .. } if !self.supports(policy) => "MESSAGES.PLAYLIST_UPDATE.MANUAL_UNAVAILABLE",
            Self::Manual { .. } => {
                if policy == InputRefreshPolicy::FORCE {
                    "MESSAGES.PLAYLIST_UPDATE.POLICY_FORCE_DESCRIPTION"
                } else if self.supports(InputRefreshPolicy::FORCE) {
                    if policy == InputRefreshPolicy::REFRESH {
                        "MESSAGES.PLAYLIST_UPDATE.POLICY_REFRESH_DESCRIPTION"
                    } else {
                        "MESSAGES.PLAYLIST_UPDATE.POLICY_UPDATE_DESCRIPTION"
                    }
                } else if policy == InputRefreshPolicy::REFRESH {
                    "MESSAGES.PLAYLIST_UPDATE.CACHE_REFRESH_DESCRIPTION"
                } else {
                    "MESSAGES.PLAYLIST_UPDATE.CACHE_UPDATE_DESCRIPTION"
                }
            }
            Self::Disabled => "MESSAGES.PLAYLIST_UPDATE.INPUT_DISABLED",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::model::InputType;

    #[test]
    fn input_update_capabilities_uses_shared_contract_for_every_type() {
        for input_type in [InputType::Xtream, InputType::Jellyfin, InputType::Emby, InputType::XtreamBatch] {
            for enabled in [false, true] {
                let input = ConfigInputDto { input_type, enabled, ..ConfigInputDto::default() };
                assert_eq!(
                    InputUpdateCapabilities::for_input(&input),
                    InputUpdateCapabilities::for_input_type(input_type, enabled)
                );
            }
        }
    }
}
