# Mixer checkout

> Findable terms: Mixer, Source, saved Live catalog, ordered candidates, stable stream ID, probe, TTFF, explicit save.

In **Sources**, double-click a saved Mixer block to open its checkout. The checkout does not select a Target; the
Source Editor saves the [Mixer canvas wiring](../configuration/source.md#mixer-canvas-wiring) separately.

The canvas has a **Mixer** tile for adding blocks, but checkout currently requires a canvas with no unsaved changes.
A newly placed and wired block cannot yet open checkout. Existing Mixers can be edited after loading a saved configuration.
Both `SourceRead` and `PlaylistRead` are required to read the saved Live catalog. Only **Save** writes the Mixer draft.

## Review and save a draft in four steps

1. **Channels**: In the current Source, name a new Mixer (existing Mixer names stay fixed to preserve Target bindings)
   and add a named channel. Only Xtream and Xtream Batch inputs are offered. Each connected input has its own column and
   saved Live catalog; open an input's list and pick a row to select the exact input and stream ID, then select
   **Add selected candidate** on the draft channel. Catalogs load lazily and stay cached while the draft is open.
   Candidates are listed in the order added; the exact input and stable stream ID identify each one. Two inputs may
   carry the same ID without conflict. Remove an entry and add it again to change its position. An empty catalog and a
   failed read are shown separately; retry a failed read without changing any playlist. A candidate may come from
   another Source. When a saved Mixer has no `input_refs`, checkout also offers the registered Xtream or Xtream Batch
   Inputs referenced by its saved candidates, as long as a Source still lists those Inputs. These extra columns do not
   add canvas wires. The Mixer is saved into its owning Source with its wiring unchanged.
2. **Categories**: Optionally name a category and assign channels from the draft. If you go back and rename or remove
   an assigned channel, remove the obsolete reference and assign the current channel before advancing again.
3. **Test**: No probe runs automatically. To measure one candidate, select **Test candidate**. This requires web
   authentication, `SourceWrite`, and a current playlist scope revision. Results show measured bandwidth, required
   bitrate (or **Unknown**), and time to first byte (TTFF). A fresh test measures bandwidth for 15 seconds after the first
   byte, with a 40 MiB limit for the bandwidth read. A stream that ends or reaches that limit too soon yields no
   measurement. **Cached HTTP sample** means the server reused the bandwidth and TTFF, not the bitrate probe.
   Use **Retry** to repeat a probe; reload configuration if the scope is
   stale. A change to the web credential invalidates in-flight results. If the Mixer's owning Source does not list the
   candidate's Input, checkout uses the Source named by the candidate's saved Input wire (`input_refs`). Without one
   unambiguous saved wire, checkout does not search other Sources for the probe; the candidate can still be reviewed and
   saved without a measurement. This does not enable cross-Source playback fallback. **Review draft** does not save the
   draft or change candidate priority. Leaving Test discards its results.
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
