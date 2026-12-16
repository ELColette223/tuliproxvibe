# 📊 Playlist Target Analytics ("Playlist > Stats")

Tuliprox computes content and electronic program guide (EPG) statistics for each target during every playlist update cycle.
These metrics are stored locally in the target storage directory and visualized in the Web UI under **Playlist > Stats**.

---

## 1. Web UI Overview

The **Stats** page is located in the sidebar under the **Playlist** section, directly below **Update**:

- **Update**: Manual playlist refreshes and execution details.
- **Stats**: Content KPIs, input-to-output ratios, EPG source health, and unmapped channel export.
- **Playlist viewer**: Catalog inspection for live channels, VOD, and series.
- **EPG**: Timeline program guide and channel mapping status.
- **Playlist settings**: Target-level playlist configuration and tuning.

The viewer overlays manual item overrides on the stored playlist, so an item can be corrected in place — see
[Playlist Item Overrides & Playlist Explorer](../configuration/playlist-overrides.md).

### Permissions

- **`playlist.read`**: Required to open the Stats page, inspect target metrics, and download the unmapped channels CSV export.
- **`playlist.write`**: Required to trigger the **Update now** action from the header.
- **`web_ui.landing_page: playlist_stats`**: Can be configured in `config.yml` as the initial dashboard landing page.

---

## 2. Page Layout and Metrics

### 2.1 Header and Target Selection

- **Target selector**: Switches the view between configured targets.
- **Update now button**: Visible only with `playlist.write` permission; triggers `POST /api/v1/playlist/update` for the selected target.
- **Meta line**: Displays configured output types, assigned inputs, relative time and duration of the last update, and the next scheduled run.

### 2.2 Key Performance Indicator (KPI) Cards

1. **Live**: Total live channels and count of distinct channel groups.
2. **Movies**: Total VOD entries and count of distinct categories.
3. **Series**: Total series entries and count of resolved episodes. Episodes are counted only when resolved during processing
   (M3U series entries or Xtream series episodes). When only part of the series is resolved, the count is a lower
   bound shown as "16+" with the tooltip "Only partially resolved"; without any resolved series it shows "—".
4. **EPG Coverage**: Percentage and count of live channels with guide data matched to a retained EPG channel.
5. **Catch-up**: Total live channels offering archive playback, alongside the maximum catch-up archive window in days.

### 2.3 Input vs. Output & Group Distribution

- **Input vs. Output bars**: Compares raw input channel counts against final curated output counts per cluster (`Live`, `Video`, `Series`),
  showing the percentage kept after filtering, mapping, and deduplication.
- **Largest live groups**: Top 5 channel groups by live stream count.

### 2.4 EPG Coverage Panel

- **Coverage ring**: SVG gauge visualizing the percentage and exact counts of mapped versus unmapped live channels.
- **Guide window**: The guide horizon expressed in days and the maximum programme end date across all mapped channels.
- **EPG sources breakdown**: Lists each EPG source contributing to the target:
  - **Input**: Source input name.
  - **Label**: File name or host of the EPG URL.
  - **URL**: Full configured EPG source URL below the label. It follows the `sanitize_sensitive_info` setting: when
    enabled (the default), hosts, credentials and sensitive query values are masked like in log output.
  - **Type**: Format (`XMLTV` or `ICS`).
  - **Guide horizon**: Retained guide span in days.
  - **Last fetch**: Relative time of the last successful fetch, or the last failure timestamp with short error text.
  - **Mapped channels**: Number of target channels drawing guide data from this source.
  - **Status badge**: `OK` or `Error`.
- **Missing EPG by group**: Distribution of unmapped live channels across the top 4 groups plus an aggregated "Other" bucket.
- **Export unmapped channels**: Downloads `analytics_unmapped.csv` for the selected target.

### 2.5 All Targets Table

An overview table summarizes metrics across every configured target:

| Column | Description |
| :--- | :--- |
| **Target** | Target name; clicking a row selects the target in the detail panel. |
| **Output** | Configured output formats (`Xtream`, `M3U`, `HDHomeRun`, `STRM`). |
| **Live** | Live stream count. |
| **Movies** | Movie (VOD) count. |
| **Series** | Series count. |
| **Episodes** | Episode count when known, "N+" when partially resolved, otherwise "—". |
| **EPG** | Visual coverage bar and percentage. |
| **Updated** | Relative timestamp of the last update run. |
| **Status** | Operational status badge. |

---

### 2.6 Mixer Status: Live channels and recommended servers

Select a Mixer Target, then open **Mixer status**. A Target with `mix: {}` still offers this view; an ordinary Target
named `mix` does not. **Back to stats** returns to the same selected Target.

- The channel list follows the configured Live mix. Filter by channel, category, or Input, and expand a row for each
  origin's configured priority, exact stream ID, last test, bandwidth and bitrate in Mbps, and time to first byte in ms.
  The address shown is the configured primary origin, even when the last test used an authorized URL alias.
- **Published** means the saved Xtream catalogue (or M3U if the Target has no Xtream output) has a matching Live row
  with the same name and exact Input/stream ID. This is not proof that a client is playing it. A missing, unreadable,
  or unsupported catalogue is shown separately. With no configured Live mix, the view shows the saved Live count if
  available and does not invent origin groups for those channels.
- **Recommended** means the best fresh Good or Acceptable origin for that channel, in that order. Ties keep the
  configured priority. An Input in maintenance is not recommended, and a disabled Target has no recommendations.
  A missing measurement, unknown bitrate or failed test does not mean the channel is offline.
- **Servers in this Mixer** counts the channels each Input contributes to, is recommended for, has a recent failure
  on, or has no recent test for. The totals describe only the selected Mixer and do not rank servers globally.

The last verified test per origin is retained in bounded memory, including typed failures. A bandwidth sample expires
60 seconds after it was taken; reusing it from cache or refreshing the view does not extend that time. Expired results
remain visible as historical observations, but cannot influence recommendations. A restart, a Sources reload or cache
eviction clears the affected observations. The status store is separate from the player's existing fallback cache.

**Refresh status** reads the latest results only. To obtain another measurement, use **Test channel** in
[Mixer checkout](mixer-checkout.md). Opening or refreshing Status neither contacts a provider nor updates the playlist.

## 3. Status Classification Rules

Each target displays one of four operational status badges:

| Status | Condition |
| :--- | :--- |
| **`Error`** | The most recent playlist update run for the target failed (`success: false`). |
| **`EPG stale`** | An assigned EPG source failed during the last update run, or the retained guide window ends within 24 hours. |
| **`OK`** | The target updated successfully and its guide data extends beyond 24 hours without source errors. |
| **`No data`** | The target has never been updated yet (`analytics: null`). |

---

## 4. Storage Files

Analytics data is persisted during target finalization:

| File Path | Description |
| :--- | :--- |
| `<storage_dir>/<target_name>/analytics.json` | JSON snapshot of `TargetAnalyticsDto`, written atomically via temporary file and rename. |
| `<storage_dir>/<target_name>/analytics_unmapped.csv` | RFC 4180 CSV export of unmapped live channels with header `group,name,epg_channel_id,input`. |
| `<storage_dir>/input_<input_name>/status.json` | Input status file containing `epg_sources` with sanitized source labels, fetch timestamps, and errors. |

Writing analytics is non-blocking: storage write errors are logged as warnings and do not fail target publication.

- **Published run**: new metrics and a new unmapped CSV are written.
- **Failed run**: previous metrics are kept and marked `success: false`; without a previous snapshot, this run's
  metrics are written as failed. The CSV is not touched.
- **Empty run** (nothing published): previous metrics and CSV are kept, only the run time is updated.
- CSV fields starting with `=`, `+`, `-` or `@` are prefixed with `'` so spreadsheets do not evaluate them.

---

## 5. REST API Endpoints

Target analytics and unmapped exports are exposed through the v1 REST API:

### `GET /api/v1/playlist/analytics`

Returns summary analytics, next scheduled update times, and execution details for all configured targets.

- **Permission**: `playlist.read`
- **Response**: JSON array wrapped in `{"targets": [...]}`. Targets without prior updates return `analytics: null`.
  `is_mixer` identifies Mixer Targets independently of the saved analytics; the response carries the playlist scope
  revision in `X-Tuliprox-Playlist-Scope-Revision`.

### `GET /api/v1/playlist/analytics/{target_id}/mixer-status`

In authenticated mode, requires `playlist.read`. Send the playlist scope revision from analytics in `If-Match`.
The read-only, `no-store` response contains `target_id`, `target_name`, `enabled`, `published_live_count` (or `null`),
`channels`, and `servers`. Each origin has `input`, the exact `stream_id`, a maintenance flag, and `last_test`
(`null`, or an object with `finished_at_ms`, `valid_for_ms`, and exactly one of `measurement` and `failure`).
Rates are in bits/s, latency is in ms, and wall timestamps are Unix milliseconds. `valid_for_ms` is the remaining
monotonic lifetime when the response is generated; zero means the retained test is expired. `recommended_origin`
and `published_origin` are zero-based indexes into that channel's `origins` array or `null`. An eligible measurement
has a one-based `rank`. An origin can include `primary_url` (scheme, host and port from the Input). The response
never includes the tested mirror URL, credentials, or provider response bodies.

Returns `404` for an unknown or non-Mixer Target, `428` without `If-Match`, and `412` if the scope is stale or Sources
change during the read. `503` means the bounded catalogue scan is busy; retry the request. This route does not run
probes, allocate provider connections, write playlists or change playback precedence.

### `GET /api/v1/playlist/analytics/{target_id}/unmapped.csv`

Streams the stored CSV file of live channels without guide data for the given target ID.

- **Permission**: `playlist.read`
- **Response**: `text/csv; charset=utf-8` stream with
  `Content-Disposition: attachment; filename="{sanitized_target_name}-unmapped.csv"`; when sanitizing leaves an empty
  name, the file is named `target-{target_id}-unmapped.csv`.
- **Status Codes**: `200 OK` on success, `404 Not Found` if no unmapped CSV exists.
