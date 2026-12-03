use crate::model::{InputRefreshPolicy, InputType};
use serde::{Deserialize, Serialize};

/// One request-local acquisition before the common target pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "policy", rename_all = "snake_case", deny_unknown_fields)]
pub enum InputUpdateAction {
    Provider(InputRefreshPolicy),
}

/// Stable input identity and its manual action. Target selection stays on the update request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputUpdateRequest {
    pub input_id: u16,
    pub action: InputUpdateAction,
}

/// The single capability contract shared by cards and backend request validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputUpdateCapabilities {
    Manual { policies: &'static [InputRefreshPolicy] },
    Disabled,
}

impl InputUpdateCapabilities {
    #[must_use]
    pub const fn for_input_type(input_type: InputType, enabled: bool) -> Self {
        if !enabled {
            return Self::Disabled;
        }
        match input_type {
            InputType::Xtream | InputType::XtreamBatch => Self::Manual {
                policies: &[InputRefreshPolicy::NORMAL, InputRefreshPolicy::REFRESH, InputRefreshPolicy::FORCE],
            },
            InputType::Jellyfin | InputType::Emby => {
                Self::Manual { policies: &[InputRefreshPolicy::NORMAL, InputRefreshPolicy::REFRESH] }
            }
        }
    }

    #[must_use]
    pub const fn policies(self) -> &'static [InputRefreshPolicy] {
        match self {
            Self::Manual { policies } => policies,
            Self::Disabled => &[],
        }
    }

    #[must_use]
    pub fn supports(self, policy: InputRefreshPolicy) -> bool { self.policies().contains(&policy) }

    #[must_use]
    pub fn supports_action(self, action: InputUpdateAction) -> bool {
        match action {
            InputUpdateAction::Provider(policy) => self.supports(policy),
        }
    }

    #[must_use]
    pub const fn rebuilds_targets(self) -> bool { matches!(self, Self::Manual { .. }) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlist_update_request_capabilities_cover_all_types_and_never_invent_force() {
        let cases =
            [(InputType::Xtream, 3), (InputType::Jellyfin, 2), (InputType::Emby, 2), (InputType::XtreamBatch, 3)];
        for (input_type, count) in cases {
            let capabilities = InputUpdateCapabilities::for_input_type(input_type, true);
            assert_eq!(capabilities.policies().len(), count, "{input_type}");
            assert_eq!(capabilities.supports(InputRefreshPolicy::FORCE), count == 3);
            assert_eq!(InputUpdateCapabilities::for_input_type(input_type, false), InputUpdateCapabilities::Disabled);
        }
    }
}
