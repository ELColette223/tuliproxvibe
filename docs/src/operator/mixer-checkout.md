# Mixer checkout

> Findable terms: Mixer, Source, saved Live catalog, ordered candidates, stable stream ID, probe, TTFF, explicit save.

Open **Source Editor**, select the Source you want to configure, then open its **Mixer** overlay. The overlay is present
for every Source, including Sources with no saved Mixers, so its `Add Mixer` action can create the first Mixer. It lists
and edits the Mixers linked to that Source. The checkout uses only inputs connected to that Source block.
Mixer is an additional Source-local configuration and does not replace **Targets**. Targets remain separate output nodes
connected to that Source; their publication, binding, and playback settings are preserved. Each Source Editor Mixer overlay
remains visually associated with that Source's input and Target nodes, but its saved Source/input/Target identity is kept
separate from the canvas IDs that are reindexed when graph blocks are removed. This keeps the Mixer Source and its surviving
Targets together when editing the graph; the overlay is not a replacement output node. Both `SourceRead` and `PlaylistRead`
are required to read the saved Live catalog. Only **Save** writes the Mixer draft.

## Review and save a draft in four steps

1. **Channels**: In the current Source, name a new Mixer (existing Mixer names stay fixed to preserve Target bindings)
   and add a named channel. Each connected input has its own column and saved Live catalog; open an input's list and pick
   a row to select the exact input and stream ID, then select **Add selected candidate** on the draft channel. Catalogs
   load lazily and stay cached while the draft is open. Candidates are listed in the order added;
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
   **Save** to append a new Mixer to the selected Source or replace the existing Mixer with its original name. Saving
   does not bind a Target, update a playlist, or change a published stream ID. **Back** retains the draft. **Close**,
   **Cancel**, or leaving Mixer discards the unsaved draft without writing.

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
