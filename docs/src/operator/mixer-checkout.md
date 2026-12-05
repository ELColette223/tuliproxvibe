# Mixer checkout (review-only draft)

> Findable terms: Mixer, Source, saved Live catalog, ordered candidates, stable stream ID, probe, cached bandwidth, TTFF.

Open **Mixer** in the Home sidebar (or use `#mixer_checkout`). Both `SourceRead` and `PlaylistRead` are required. Mixer
is separate from the Source Editor and is not a configurable landing page. It starts a new draft in memory and does
not edit any saved Mixer, Source, Target, or output.

## Review a draft in four steps

1. **Channels**: Choose a configured Source, name the Mixer, and add a named channel. Choose one of the Source's
   registered inputs to read its saved Live catalog, then pick a channel and select **Add selected candidate** on the
   draft channel. Switch inputs to add alternatives from the same Source. Candidates are listed in the order added;
   the exact input and stable stream ID identify each one. Two inputs may carry the same ID without conflict. Remove
   an entry and add it again to change its position. An empty catalog and a failed read are shown separately; retry a
   failed read without changing any playlist.
2. **Categories**: Optionally name a category and assign channels from the draft. If you go back and rename or remove
   an assigned channel, remove the obsolete reference and assign the current channel before advancing again.
3. **Test**: Web authentication must be enabled, and the signed-in user must have `SourceWrite` plus a current
   playlist scope revision. Select **Test candidate** to measure one saved Live candidate at a time. Results show
   measured bandwidth, required bitrate (or **Unknown**), and time to first byte
   (TTFF). **Cached HTTP sample** means the server reused bandwidth and TTFF, not that it reused the bitrate probe.
   Select **Retry** after a failure or to test the same candidate again. If the scope is stale, reload configuration.
   Probes use the current web credential. A sign-out or credential change in another tab invalidates an in-flight
   result and resets the draft if access to testing is lost. Testing is optional: **Review draft** advances without
   saving or changing candidate priority.
4. **Confirmation**: Review the Mixer name, channels, candidate priority, and categories. The summary is read-only
   and has no save or publish action. **Back** retains the draft. **Close**, **Cancel**, changing the Source, or leaving
   Mixer discards it.

The picker only accepts rows of type `Live` in the Live catalog of the selected input with a nonblank stable stream
ID. URLs, provider-ID fallbacks, and virtual IDs are not accepted. Changing inputs discards the previous picker
selection, not the candidates already added to the draft. If the configured list of Sources or their inputs changes
while Mixer is open, or its playlist scope revision changes, reselect the Source and start a new draft. Probe results
belong to the current visit to Test and are discarded when you leave that step.

See the [Mixer configuration contract](../configuration/source.md#32-mixer-contract-mixers) for saved configuration
and the [frontend implementation notes](../build-and-deploy.md#mixer-checkout-draft) for state and tests.
