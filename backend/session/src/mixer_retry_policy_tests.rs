use crate::stream_options::MixerRetryPolicy;

#[test]
fn mixer_retry_policy_is_disabled_by_default_and_explicitly_opted_in() {
    assert_eq!(MixerRetryPolicy::default(), MixerRetryPolicy::Disabled);
    assert!(MixerRetryPolicy::Enabled.is_enabled());
    assert!(!MixerRetryPolicy::Disabled.is_enabled());
}
