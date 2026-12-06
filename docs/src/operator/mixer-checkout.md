# Mixer checkout

> Findable terms: Mixer, Source, saved Live catalog, ordered candidates, explicit save, stale Source revision.

Open **Mixer** in the Home sidebar (or use `#mixer_checkout`). Both `SourceRead` and `PlaylistRead` are required.
The checkout starts a new draft in memory. Only an explicit save can append its Mixer definition to the Source.

## Review and save a draft in four steps

1. **Channels**: Choose a configured Source, name the Mixer, and add a named channel. Choose one of the Source's
   registered inputs to read its saved Live catalog, then pick a channel and select **Add selected candidate** on the
   draft channel. Switch inputs to add alternatives from the same Source. Candidates are listed in the order added;
   the exact input and stable stream ID identify each one. Two inputs may carry the same ID without conflict. Remove
   an entry and add it again to change its position. An empty catalog and a failed read are shown separately; retry a
   failed read without changing any playlist.
2. **Categories**: Optionally name a category and assign channels from the draft. If you go back and rename or remove
   an assigned channel, remove the obsolete reference and assign the current channel before advancing again.
3. **Test**: Testing is unavailable in this view. **Continue without test** is required to reach Confirmation; no
   probe, playback, or measurement runs.
4. **Confirmation**: Review the Mixer name, channels, candidate priority, and categories. With `SourceWrite`, select
   **Save** to append the Mixer to the selected Source. Saving does not bind a Target, update a playlist, or change a
   published stream ID. **Back** retains the draft. **Close**, **Cancel**, changing the Source, or leaving Mixer discards
   the unsaved draft without writing.

A missing or changed Source-file revision prevents saving. The checkout does not retry or replace a stale revision
with a newer one. If configuration changed while editing and the save is rejected, reload the configuration and
review a new draft before saving. A Sources GET associates its revision with the exact `AppConfigDto` snapshot delivered
to the view. Keep that snapshot identity synchronized through `ConfigContext`; equal-valued refreshed DTOs must not hide
a new snapshot from the checkout or its revision check.

The picker only accepts rows of type `Live` in the Live catalog of the selected input with a nonblank stable stream
ID. URLs, provider-ID fallbacks, and virtual IDs are not accepted. Changing inputs discards the previous picker
selection, not the candidates already added to the draft. If the configured list of Sources or their inputs changes
while Mixer is open, reselect the Source and start a new draft.

See the [Mixer configuration contract](../configuration/source.md#32-mixer-contract-mixers) for saved configuration
and the [frontend implementation notes](../build-and-deploy.md#mixer-checkout-draft) for state and tests.
