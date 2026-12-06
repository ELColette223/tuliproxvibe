# Mixer checkout

> Findable terms: Mixer, Source, saved Live catalog, ordered candidates, stable stream ID, probe, TTFF, explicit save.

Open **Mixer** in the Home sidebar (or use `#mixer_checkout`). Both `SourceRead` and `PlaylistRead` are required.
Mixer is separate from the Source Editor. It starts a new draft in memory; only **Save** writes it to the Source.

## Review and save a draft in four steps

1. **Channels**: Choose a configured Source, name the Mixer, and add a named channel. Choose one of the Source's
   registered inputs to read its saved Live catalog, then pick a channel and select **Add selected candidate** on the
   draft channel. Switch inputs to add alternatives from the same Source. Candidates are listed in the order added;
   the exact input and stable stream ID identify each one. Two inputs may carry the same ID without conflict. Remove
   an entry and add it again to change its position. An empty catalog and a failed read are shown separately; retry a
   failed read without changing any playlist.
2. **Categories**: Optionally name a category and assign channels from the draft. If you go back and rename or remove
   an assigned channel, remove the obsolete reference and assign the current channel before advancing again.
3. **Test**: No probe runs automatically. To measure one candidate, select **Test candidate**. This requires web
   authentication, `SourceWrite`, and a current playlist scope revision. Results show measured bandwidth, required
   bitrate (or **Unknown**), and time to first byte (TTFF). **Cached HTTP sample** means the server reused the bandwidth
   and TTFF measurements, not the bitrate probe. Use **Retry** to repeat a probe; reload configuration if the scope is
   stale. A change to the web credential invalidates in-flight results. Select **Review draft** with or without a probe:
   it does not save the draft or change candidate priority. Leaving Test discards its results.
4. **Confirmation**: Review the Mixer name, channels, candidate priority, and categories. With `SourceWrite`, select
   **Save** to append the Mixer to the selected Source. Saving does not bind a Target, update a playlist, or change a
   published stream ID. **Back** retains the draft. **Close**, **Cancel**, changing the Source, or leaving Mixer discards
   the unsaved draft without writing.

Save uses the **Source-file revision** from Source selection, not the playlist scope revision used for testing. If the
file revision is missing or already known to have changed, checkout does not send a save. If the file changed on the
server before the write, the server rejects the save with **HTTP 409 Conflict**. The draft stays unsaved; checkout does
not retry with a newer revision. Reload configuration and review a new draft before saving.

The picker only accepts rows of type `Live` in the Live catalog of the selected input with a nonblank stable stream
ID. URLs, provider-ID fallbacks, and virtual IDs are not accepted. Changing inputs discards the previous picker
selection, not the candidates already added to the draft. If the configured list of Sources or their inputs changes
while Mixer is open, or its playlist scope revision changes, reselect the Source and start a new draft.

See the [Mixer configuration contract](../configuration/source.md#32-mixer-contract-mixers) for saved configuration
and the [frontend implementation notes](../build-and-deploy.md#mixer-checkout-draft) for state and tests.
