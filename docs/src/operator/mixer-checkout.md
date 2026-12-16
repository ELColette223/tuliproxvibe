# Mixer checkout

> Findable terms: Mixer, Source, saved Live catalog, ordered candidates, stable stream ID, probe, TTFF, explicit save.

In **Sources**, add a **Mixer** tile under **Targets**. It creates a Mixer Target: connect its Xtream or Xtream Batch
Inputs to it and its Outputs after it, like any Target. Double-click the Target to open checkout, including when its
wires or other canvas changes are not yet saved. The checkout does not select the Inputs or destinations; the wires do.
Both `SourceRead` and `PlaylistRead` are required to read the saved Live catalog. Nothing is written until
**Save** in Confirmation.

A Mixer saved by the previous format still appears as a block between the Inputs and a Target. Double-clicking it
explains that it has to be recreated as a Mixer Target; it is not converted and keeps delivering until you remove it
from `source.yml`.

**Target options** in the checkout header opens the ordinary Target form, where a saved Mixer Target is renamed and
gets its filter, sort and mapping. The checkout itself edits only the mix.

## Review and save a draft in four steps

Select any step in the header to open it directly. Opening **Test** does not run a probe and does not require a trip
through **Categories**. **Confirmation** checks the whole draft first and returns you to the channel or category to fix
if anything is incomplete. Navigation never writes configuration.

1. **Channels**: Name a new Mixer Target. Use **Channel to edit** to search the final channels, the arrows beside
   it to move to the previous or next channel, or **Add channel** to create one. **Rename** opens the name field
   and the separate **Remove channel** action. Switching channels does not reset the catalog search or scroll position.
   - **Open catalogs** reads the saved Live catalogs without a search. **Search all Inputs by title or stream ID**
     filters all connected catalogs, including ones not yet open. **Find “channel name”** fills in the current final
     channel's name to compare its versions. Scroll through every match or browse the full list with an empty search;
     while a row is focused, use arrows, Page Up/Down, Home/End and Enter/Space.
   - Up to three Input cards fit across the strip; scroll horizontally or use **Go to source** to jump to a card.
     Each card shows its match count. Catalog reads never contact providers or update playlists. Empty catalogs,
     no matches, denied reads, and failed reads have distinct states.
   - Mark or unmark a stream to add or remove it immediately in the active channel's draft. A checkmark and number
     show its priority. The adjacent **Sources** panel (expandable on narrow screens) shows only that channel's
     sources. Use the arrows to change their order, or remove an entry directly. Stream identity is the exact
     `(input, stream ID)` pair; identical titles or IDs from different Inputs remain separate.
2. **Categories**: Optionally name a category and assign channels from the draft. If you go back and rename or remove
   an assigned channel, remove the obsolete reference and assign the current channel before advancing again.
3. **Test**: Select a final channel on the left (or from the selector on narrow screens), then choose **Test channel**.
   The checkout queues its eligible origins together, with up to four requests running at a time and the normal
   provider slot limits. **Test source** and **Retry** act on one row. You can switch channels and start another test
   while the first runs. Each row finishes independently and stays in the configured priority order.
   - Each row shows the configured primary address (scheme, host and port), not the mirror serving the test.
     With authorized Xtream URL aliases, an opening failure or first-payload timeout can take the probe to the
     next mirror under the same account reservation. HTTP errors and low QoS do not trigger a mirror change.
     A successful mirror sample is retained for the same Input and stream ID.
   - Results show bandwidth and required bitrate in decimal **Mbps**, and time to first byte in **ms**. With a known
     bitrate, **Insufficient** means below the required rate, **Acceptable** means at least that rate but less than
     double, and **Good** means at least double. A bitrate may be marked **Estimated**. An unknown bitrate or a failed
     request is not a QoS grade. **Cached HTTP sample** reuses bandwidth and TTFF, not the separate bitrate probe.
   - Tests require web authentication, `SourceWrite`, and the current playlist scope revision. A connected Input in
     another Source can be tested only when the saved wire resolves; checkout does not search for an alternative
     Source. Leaving Test, closing checkout, or changing the credential or configuration snapshot stops outstanding
     requests and clears their results. When the endpoint rejects the session or scope (`401`/`403`/`412`/`428`), the
     origins still waiting are failed locally instead of repeating the same rejected request. Reload configuration if
     the scope is stale.
   - To match a Test result to its server log entry, look for `Mixer probe` and the Input name and stream ID. Successful
     tests log at `info`; provider failures log at `warn` with the failing stage, any upstream HTTP status, and the
     exact check that blocked a redirect. Expected rejections, such as a busy provider slot or a stale revision, log
     at `debug`. The probe does not log provider addresses, credentials, or response bodies.
   - See the [probe contract](../rest-api-cookbook.md#test-a-mixer-live-candidate) for sampling limits and error codes.
     Testing is optional and does not reconfigure playback, update a playlist or save the draft. For saved Mixer
     channels, [Playlist → Stats → Mixer status](playlist-analytics.md#26-mixer-status-live-channels-and-recommended-servers)
     shows the last retained test for each origin without making a new test request.
4. **Confirmation**: Review the Mixer name, channels, candidate priority, and categories. With `SourceWrite`, select
   **Save** to commit the definition, the Mixer wires, and the other pending canvas edits in one Sources save. This
   does not run a playlist update. **Back** retains the draft. **Close** or **Cancel** discards unconfirmed checkout
   edits without writing or discarding the other canvas edits.

Save uses the **Source-file revision** from the editor snapshot, not the playlist scope revision used for testing. If the
file revision is missing or already known to have changed, checkout does not send a save. If the file changed on the
server before the write, the server rejects the save with **HTTP 409 Conflict**. The draft stays unsaved; checkout does
not retry with a newer revision. Reload configuration and review a new draft before saving.

The picker only accepts rows of type `Live` in the connected Input's saved Live catalog with a nonblank stable stream
ID. URLs, provider-ID fallbacks, and virtual IDs are not accepted. Searching or switching channels does not remove any
selected origins. If the configured Inputs or the playlist scope revision changes while checkout is open, reopen the
Mixer and review the draft before saving.

See the [Mixer configuration contract](../configuration/source.md#32-mixer-contract-mixers) for saved configuration
and the [frontend implementation notes](../build-and-deploy.md#mixer-checkout-draft) for state and tests.
