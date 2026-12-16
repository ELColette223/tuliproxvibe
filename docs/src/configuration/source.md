# 🔌 Pillar 2: `source.yml` (Inputs, Panel API & Targets)

> Findable terms: supported inputs, unsupported inputs, migration, Xtream Codes, Xtream batch CSV, Jellyfin, Emby, M3U output, STRM, HDHomeRun.

The `source.yml` serves as the central orchestration hub for all data flows within Tuliprox.
It defines the lifecycle of a stream—from the upstream provider to the end-user device—through three primary
architectural layers:

* **`provider` (Resilience Layer):** Defines backend endpoints and failover logic.
  Use this to implement intelligent URL rotation and ensure high availability across multiple mirrors.
* **`inputs` (Ingestion Layer):** Manages upstream data sources. This layer handles credential management, connection
  pooling via **Aliases**,
  and automated account lifecycle management through **Panel API** integration.
* **`sources` & `targets` (Egress Layer):** The final mapping stage where ingested data is filtered, transformed,
  and routed to specific **Targets** (M3U, Xtream, Strm or HDHomeRun) for consumption by end devices.

## Top-level entries

```yaml
templates:
provider:
inputs:
sources:
```

| Block       | Description                                                           | Link                                                       |
| :---------- | :-------------------------------------------------------------------- | :--------------------------------------------------------- |
| `templates` | *(Legacy)* Inline templates for filter macros. Prefer `template.yml`. |                                                            |
| `provider`  | Provider Failover & DNS Rotation definitions.                         | [See section](#1-provider-failover--dns-rotation-provider) |
| `inputs`    | Data Sources (Xtream, Xtream Batch, Jellyfin, Emby).                  | [See section](#2-inputs-data-sources-inputs)               |
| `sources`   | Routing logic combining inputs to output targets.                     | [See section](#3-routing--targets-sources)                 |

---

## 1. Provider Failover & DNS Rotation (`provider`)

Tuliprox includes a robust failover engine for unstable IPTV providers. You can define backup URLs and intelligent IP
rotation.

Define a `provider` block globally in `source.yml` to specify multiple backup URLs:

```yaml
provider:
  - name: my_failover_provider
    urls:
      - http://primary.example.com
      - http://backup.example.com
    provider_url_selection_policy: resume_last_working  # or restart_from_first
    dns:
      enabled: true
      refresh_secs: 300
      prefer: ipv4  # system, ipv4, ipv6
      schemes: [ http, https ]
      keep_vhost: true
      max_addrs: 2
      on_resolve_error: keep_last_good  # or fallback_to_hostname
      on_connect_error: try_next_ip     # or rotate_provider_url
      overrides:
        "primary.example.com":
          - 203.0.113.10
```

### Provider Parameters (`provider[]`)

| Parameter                       | Type   | Default               | Technical Impact                                                                                                                                                                                             |
| :------------------------------ | :----- | :-------------------- | :----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `name`                          | String | required              | Internal provider identifier referenced by `provider://<name>` URLs. Must be unique within the provider list.                                                                                                |
| `urls`                          | List   | required              | Ordered failover URL list for this provider. Tuliprox rotates through these URLs within a request when failover is triggered.                                                                                |
| `provider_url_selection_policy` | Enum   | `resume_last_working` | Controls how a new request chooses its starting URL. `resume_last_working` starts at the last successful URL. `restart_from_first` always begins again at `urls[0]` and only fails over within that request. |
| `dns`                           | Object | unset                 | Optional DNS/IP rotation settings for the provider. See the table below.                                                                                                                                     |

### DNS Rotation Parameters (`provider.dns`)

| Parameter          | Type | Default          | Technical Impact                                                                                                                                                                              |
| :----------------- | :--- | :--------------- | :-------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `refresh_secs`     | Int  | `300`            | The interval in seconds the background task resolves the hostnames. (Minimum effective value is 10).                                                                                          |
| `prefer`           | Enum | `system`         | Which IP protocol to prefer during DNS resolution. Options: `system`, `ipv4`, `ipv6`.                                                                                                         |
| `max_addrs`        | Int  | `None`           | Hard limit on the number of resolved IPs to retain per host.                                                                                                                                  |
| `schemes`          | List | `[http, https]`  | The HTTP schemes that IP connection rotation applies to.                                                                                                                                      |
| `keep_vhost`       | Bool | `false`          | If `true`, the `Host` header retains the original `hostname[:port]`. If `false`, it uses `IP[:port]`. Essential for reverse proxies upstream!                                                 |
| `on_resolve_error` | Enum | `keep_last_good` | Policy on DNS resolution failure. Options: `keep_last_good` (uses cached IPs), `fallback_to_hostname` (clears cache, forcing host lookup).                                                    |
| `on_connect_error` | Enum | `try_next_ip`    | Policy on TCP connection failure. Options: `try_next_ip` (cycles to the next resolved IP for the same host), `rotate_provider_url` (instantly fails over to the next URL in the `urls` list). |

### 1.1 DNS Resolved IP Persistence

Resolved IPs are persisted to `{storage_dir}/provider_dns_resolved.json` (not to `source.yml`).
This file is written atomically after each DNS refresh cycle and read at startup to seed DNS caches before the
background resolver
completes its first cycle.
On config hot-reloads, DNS caches are carried over from previous provider instances so that resolved IPs are available
immediately.

### Failover Triggers

Tuliprox automatically switches URLs or DNS IPs on failure.
Failover **DOES** occur on:

* Network Timeouts
* HTTP 5xx errors (500, 502, 503, 504)
* HTTP 404 / 410 / 429

Failover **DOES NOT** trigger on:

* HTTP 401 / 403 (Authentication errors, to avoid rotating due to a banned account).

<a id="binding-a-provider-to-an-independent-playlist"></a>

### Binding a provider to mapped playback URLs

A `provider://<name>` URL only resolves on an input that knows the profile `<name>`. An input learns it when its own
`url` or one of its alias `url` values starts with `provider://`.

If the Xtream catalog is fetched from a plain `http(s)://` URL while the media
streams live on CDN hosts, a mapping can rewrite the channel URLs to `provider://cdn/...`. Without a binding, playback
fails before the master playlist with `Provider config for 'cdn' not found in input '<input>'` (HTTP 503).

Set `playback_provider` on the input to attach the profile without changing the playlist URL or the real accounts:

```yaml
provider:
  - name: cdn
    urls:
      - http://pl.example.com:4000
      - http://eu.example.com:4000
    provider_url_selection_policy: restart_from_first

inputs:
  - name: Provider
    type: xtream
    url: http://catalog.example.com:4000
    username: "${env:PROVIDER_USER}"
    password: "${env:PROVIDER_PASS}"
    playback_provider: cdn

sources:
  - inputs:
      - Provider
    targets:
      - name: cdn_target
        mapping:
          - cdn_mapping
        output:
          - type: m3u
```

The mapping rule lives in [`mapping.yml`](./mapping-dsl.md):

```yaml
mappings:
  mapping:
    - id: cdn_mapping
      mapper:
        - filter: Url ~ "^http://(pl|eu)[.]example[.]com:4000/"
          script: |
            parts = @Url ~ "^http://[^/]+/(?P<rest>.*)$"
            @Url = concat("provider://cdn/", parts.rest)
```

The field does not change playlist download, credentials, or connection limits. It makes `provider://<name>/...`
URLs resolvable and enables profile-aware failover and recovery across playback:

* **HLS entry resolution**: Mapped `provider://<profile>/...` media URLs retain their profile; unknown profiles fail
  closed. Plain HTTP URLs remain unchanged.
* **Pinned session recovery**: Live HLS outage recovery cycles across alternative profile URLs within the active
  attempt without consuming duplicate retry budget.

Aliases inherit the binding.

## 2. Inputs (Data Sources) (`inputs`)

Only four input types are supported: `xtream`, `xtream_batch`, `jellyfin`, and `emby`. These are the allowed values of
`inputs[].type`; omitted values default to `xtream`, while explicit removed input types are rejected.

<a id="25-staged-sources-staged"></a>

### Migrating from a removed input type

Explicit `m3u`, `m3u_batch`, `stalker`, `stalker_batch`, `library`, `staged`, `plex`, `silo`, and `plugin` inputs are
rejected, even if disabled. They are not converted. Remove the old definition and any routing references to it, or set
up a new supported connection with its own URL, credentials and settings. Merely changing the `type` does not turn an
M3U playlist URL, a portal URL, a local path, or a plugin into an Xtream API. Move local media into a Jellyfin or Emby
library if you want to import it, and remove the old `library:` block from `config.yml` and any `LibraryScan` schedule.

This restriction does **not** change `sources[].targets[].output`. M3U is an independent output, alongside Xtream, STRM,
HDHomeRun and [plugin outputs](../plugins/events-notifications-inputs.md#output-providers). Keep your output and user
settings if they still point to the targets you want. HLS (`.m3u8`) remains a playback protocol; removing M3U playlist
inputs does not remove HLS streaming or proxying.

```yaml
inputs:
  - name: my_provider
    type: xtream
    url: provider://my_failover_provider
    username: "${env:PROVIDER_USER}"
    password: "${env:PROVIDER_PASS}"
    enabled: true
    sequential_group: 1
    cache_duration: 1d
    persist: ./playlist_
    playback_provider: my_failover_provider # optional, see below
    method: GET
    exp_date: "2028-11-30 12:34:12"
    headers: { }
    options: { }
    epg: { }
    aliases: [ ]
```

`provider://my_failover_provider` uses the named profile from the [provider section](#1-provider-failover--dns-rotation-provider).
For a single server, use its HTTP(S) base URL instead, and omit `playback_provider` unless mapped playback URLs need it.

### Input Base Parameters

| Parameter               | Type   | Required        | Default  | Technical Impact & Background                                                                                                                                                                                                                                                                                                                                                                                                            |
| :---------------------- | :----- | :-------------: | :------- | :--------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `name`                  | String | Yes             |          | Internal reference ID for Tuliprox. Must be strictly unique. Critical for persistent UUID generation!                                                                                                                                                                                                                                                                                                                                    |
| `type`                  | Enum   | No              | `xtream` | Allowed: `xtream`, `xtream_batch` (local account CSV or inline aliases), `jellyfin` and `emby`.                                                                                                                                                                                                                                                                                                                                          |
| `url`                   | String | Yes*            |          | Server base URL (`http://` or `https://`), `provider://<name>` for Xtream failover, or `batch://` for a local Xtream account CSV. *Omit only for an inline Xtream batch.*                                                                                                                                                                                                                                                                |
| `username` / `password` | String | Depends on type |          | Required for an Xtream account. For CSV-backed batch inputs, set credentials in the CSV rows, not the parent input. Jellyfin and Emby can use a login instead of a token or API key.                                                                                                                                                                                                                                                     |
| `enabled`               | Bool   | No              | `true`   | If `false`, this input is completely ignored in all processing.                                                                                                                                                                                                                                                                                                                                                                          |
| `sequential_group`      | Int    | No              |          | Non-zero process-wide group ID. With `process_parallel: true`, complete refreshes of inputs sharing an ID run one after another. Different groups and ungrouped inputs may overlap.                                                                                                                                                                                                                                                      |
| `cache_duration`        | String | No              | `0`      | **Crucial:** Determines how often Tuliprox actually downloads the raw list from the provider. At `1d` (1 day), Tuliprox serves from its local `.db` for 24 hours, even if you trigger hourly updates. This heavily protects against provider bans! Supported units are `s`, `m`, `h`, and `d`. If `cache_duration` is set, the cached provider playlist stored on disk is reused for subsequent updates instead of downloading it again. |
| `persist`               | String | No              |          | Optional prefix (e.g., `./playlist_`) for persisting downloaded raw Xtream lists.                                                                                                                                                                                                                                                                                                                                                        |
| `playback_provider`     | String | No              |          | Name of a global `provider` profile bound to this input for `provider://` URLs created by a mapping. Only needed when input and alias `url` values are plain `http(s)://`; see [Binding a provider to mapped playback URLs](#binding-a-provider-to-mapped-playback-urls). Startup fails for unknown names.                                                                                                                               |
| `method`                | Enum   | No              | `GET`    | HTTP Request method for playlist downloads (`GET` or `POST`).                                                                                                                                                                                                                                                                                                                                                                            |
| `exp_date`              | Mixed  | No              |          | Expiration date as `"YYYY-MM-DD HH:MM:SS"` or Unix timestamp. In server mode, Tuliprox refreshes missing or soon-expiring Xtream account dates through the account's `player_api.php` credentials; see [Automatic Xtream Expiration Refresh](#automatic-xtream-expiration-refresh).                                                                                                                                                      |
| `headers`               | Dict   | No              |          | Custom HTTP headers for the download (e.g., `User-Agent: My-Player`).                                                                                                                                                                                                                                                                                                                                                                    |
| `epg`                   | Object | No              |          | Allows mapping of external XMLTV files (see [below](#input-subsections-object-keys)).                                                                                                                                                                                                                                                                                                                                                    |
| `aliases`               | List   | No              |          | Connection pooling / Sub-accounts (see [below](#input-subsections-object-keys)).                                                                                                                                                                                                                                                                                                                                                         |
| `panel_api`             | Object | No              |          | Automated reseller account generation (see [below](#input-subsections-object-keys)).                                                                                                                                                                                                                                                                                                                                                     |
| `media_server`          | Object | Yes*            |          | Library selection and credentials. *Mandatory for `jellyfin` and `emby` only.* See [Media server inputs](#27-media-server-inputs-jellyfin-emby).                                                                                                                                                                                                                                                                                         |

#### Input URL Schemes (`inputs[].url`)

Tuliprox utilizes a flexible URI-based system to define where input data originates.
Depending on the prefix used, the engine switches between remote downloads, local file access, or internal failover
logic.

| Scheme            | Target Type     | Technical Impact & Background                                                                                                                                                                                                                                                                                                 |
| :---------------- | :-------------- | :---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **`http(s)://`**  | Remote Server   | Standard method for downloading playlists from provider endpoints.                                                                                                                                                                                                                                                            |
| **`provider://`** | Failover System | Resolves the URL via internal `provider` definitions. **Pro-Tip:** Use this to implement automatic rotation or failover between multiple mirrors/gateways of the same provider. New requests honor `provider_url_selection_policy`, so they can either resume from the last healthy URL or always restart from the first URL. |
| **`batch://`**    | CSV File        | Dedicated scheme for bulk alias management. Points to a local `;` separated CSV file (e.g., `batch://./aliases.csv`).                                                                                                                                                                                                         |

For local Xtream CSVs, use a `batch://` URL. The same prefix on a supported `type: xtream` definition selects Xtream
batch processing; it never converts a removed input type. See [Batch CSV Offloading](#batch-csv-offloading-batch).

### Input Subsections (Object Keys)

| Block          | Description                                                                | Link                                                             |
| :------------- | :------------------------------------------------------------------------- | :--------------------------------------------------------------- |
| `headers`      | Custom HTTP request headers for playlist and EPG downloads.                | [See Headers](#21-headers-headers)                               |
| `options`      | Behavior controls for metadata resolution, stream probing, and skip logic. | [See Options](#22-input-options-options)                         |
| `epg`          | XMLTV source management and Smart Match fuzzy logic settings.              | [See EPG](#23-epg-assignment--smart-match-epg)                   |
| `aliases`      | Connection pooling for multiple subscriptions from the same provider.      | [See Aliases](#24-provider-aliases-aliases--batch)               |
| `panel_api`    | Automated reseller panel integration (provisioning/renewal).               | [See Panel API](#26-provider-panel-api-panel_api)                |
| `media_server` | Library selection, credentials and catalog options for Jellyfin and Emby.  | [See Media server inputs](#27-media-server-inputs-jellyfin-emby) |

---

### 2.1 Headers (`headers`)

Allows the injection of custom HTTP headers into outgoing requests for this specific provider.
This is often required for providers that enforce `User-Agent` whitelisting or specific authorization tokens.

| Parameter       | Type   | Technical Impact & Background                                        |
| :-------------- | :----- | :------------------------------------------------------------------- |
| `User-Agent`    | String | Mimics a specific player or browser to prevent 403 Forbidden errors. |
| `Authorization` | String | Manual token injection if required by the upstream API.              |
| `Referer`       | String | Can be used to bypass basic hotlink protections.                     |

```yaml
headers:
  User-Agent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Tuliprox/3.0"
  X-Custom-Auth: "${env:PROVIDER_HEADER_TOKEN}"
```

> **Note:** Some Flussonic providers select the catch-up format by `User-Agent`. With a VLC User-Agent (for example
> `VLC/3.0.21 LibVLC/3.0.21`), they return separate fMP4 video and audio renditions whose initialization objects
> (`.hls.fmp4`) fail with `403 Forbidden`, while the playlists still return `200`. The ffmpeg default User-Agent
> (`Lavf/…`) receives a combined MPEG-TS rendition that plays. If catch-up stops at the fMP4 initialization
> object, set a non-VLC `User-Agent` for this input. Then check that live and VOD playback still work, because
> some providers require a specific User-Agent.
---

### 2.2 Input Options (`options`)

Controls the behavior during download and asynchronous metadata resolution (see the *Metadata Update* chapter) for this
specific provider.

| Parameter                                  | Type   | Default | Technical Impact & Background                                                                                                                                                                                 |
| :----------------------------------------- | :----- | :------ | :------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `skip_live` / `skip_vod` / `skip_series`   | Bool   | `false` | Immediately ignores entire categories during Xtream ingestion. Saves massive amounts of RAM and runtime if you only want specific clusters from a provider.                                                   |
| `update_quality.live` / `.vod` / `.series` | Int    | `0`     | Rejects an Xtream cluster when its item count differs too much from the last accepted cluster. Values are percentages from `0` through `100`; `0` disables the guard.                                         |
| `xtream_live_stream_without_extension`     | Bool   | `false` | Strips `.ts` from generated stream URLs.                                                                                                                                                                      |
| `xtream_live_stream_use_prefix`            | Bool   | `true`  | Injects the `/live/` prefix into URLs.                                                                                                                                                                        |
| `disable_hls_streaming`                    | Bool   | `false` | Rewrites live `.m3u8` requests to `.ts` and bypasses Tuliprox HLS handling.                                                                                                                                   |
| `user_agent_stream_index`                  | Bool   | `false` | Appends a process-local stream index to upstream `User-Agent` requests (e.g. `VLC/3.0 42`), keeping it stable for the session.                                                                                |
| `flussonic_hls_audio_tracks`               | Bool   | `false` | Labels fragmented-MP4 HLS objects below Flussonic `tracks-a<N>` paths as `audio/mp4` when the provider sends no specific `Content-Type`. Enable only for Flussonic sources.                                   |
| `resolve_tmdb`                             | Bool   | `false` | Enables TMDB queries for this specific input based on parsed titles to fill missing posters and release years.                                                                                                |
| `resolve_background`                       | Bool   | `true`  | Metadata scans run asynchronously in the background so the general playlist update (which blocks clients) finishes instantly.                                                                                 |
| `resolve_series` / `resolve_vod`           | Bool   | `false` | Fetches missing details like Plot or Cast via the Provider's API (`get_vod_info` / `get_series_info`).                                                                                                        |
| `probe_series` / `probe_vod`               | Bool   | `false` | Allows explicit FFprobe analysis of movies or entire TV show seasons.                                                                                                                                         |
| `probe_live`                               | Bool   | `false` | Allows FFprobe to periodically tap into Live-TV streams in the background.                                                                                                                                    |
| `probe_live_interval_hours`                | Int    | `120`   | Interval after which a Live stream is re-analyzed (Important as backup streams often change resolutions).                                                                                                     |
| `resolve_delay` / `probe_delay`            | Int    | `2`     | **Ban Protection:** Hard wait time (in seconds) between API or Probe requests to the *same* provider! Prevents API spamming.                                                                                  |
| `resolve_filter`                           | String | -       | Filter expression to selectively resolve only entries matching the condition. Uses the same Filter syntax.                                                                                                    |
| `probe_filter`                             | String | -       | Filter expression to selectively probe only entries matching the condition. Uses the same Filter syntax.                                                                                                      |
| `default_container_extension`              | String | `mp4`   | Extension published when neither the provider nor the stream URL states one (default `mp4`). Applied at delivery, never stored; a configured value replaces the default but never overrides a provider value. |

> **Note:** For `resolve_vod` and `resolve_series`, data is cached per input and only new or changed entries are
> updated.

#### Update quality guard

`update_quality` protects Live, VOD, and Series clusters from unexpectedly small or large provider responses. It is
available for Xtream and expanded Xtream batch inputs.

```yaml
inputs:
  - name: guarded-provider
    type: xtream
    url: https://provider.example
    username: user
    password: password
    options:
      update_quality:
        live: 90
        vod: 90
        series: 100
```

Each value is a minimum percentage of similarity between the previous and candidate item counts:

* `0` disables the additional check and preserves the behavior of existing configurations.
* `90` accepts counts from 90% through 110% of the previous count, including both boundaries.
* `100` accepts only an identical item count.

With no previous cluster, the first non-empty candidate is accepted as the baseline; an empty candidate is not. A
rejected Xtream cluster retains its active cluster database and associated categories. Accepted clusters from the same
update continue to publication, so targets receive newly accepted clusters together with retained clusters. The input
remains usable and the update is reported as partial. Only the rejected cluster is marked for retry in the input cache.

#### Minimal Xtream MPEG-TS Example

```yaml
inputs:
  - name: ts-capable-provider
    type: xtream
    url: http://provider.example
    username: user
    password: pass
    options:
      disable_hls_streaming: true
```

#### Stable User-Agent Stream Index Example

```yaml
inputs:
  - name: indexed-provider
    type: xtream
    url: http://provider.example
    username: user
    password: pass
    headers:
      User-Agent: VLC/3.0
    options:
      user_agent_stream_index: true
```

The resulting upstream requests use a value such as `User-Agent: VLC/3.0 42`. The counter is global to the running
Tuliprox process and uses a 64-bit value to avoid reusing an index while an older session is still active. It starts
again when the process restarts. Shared playback uses the identity of the shared upstream session.

### 2.3 EPG Assignment & Smart Match (`epg`)

Tuliprox can load external EPG sources and map them intelligently using advanced fuzzy matching to streams that are
missing a valid EPG ID.

The `epg.sources` list supports the following source types:

* **XMLTV** sources, which provide complete XMLTV channel and programme data.
* **ICS calendar** sources, which import iCalendar events and convert them into a virtual XMLTV-compatible EPG channel.

Tuliprox aggregates all configured EPG sources and assigns EPG data based on priority and matching rules.

From each XMLTV `<programme>`, Tuliprox keeps `title`, the first `sub-title`, `desc`, `category` (with `lang`),
`icon`, every `episode-num` and the `live`, `new` and `previously-shown` flags. The `xmltv.php` output writes them
back under the same programme. `episode-num` elements keep their `system` attribute and text unchanged and in source
order (for example `xmltv_ns`, `onscreen` or `themoviedb.org`). Other programme elements are not passed through.

#### Use the VOD catalogue as an Xtream archive

A test channel can play a still image live and offer films from the same target for replay. Add its guide ID
and archive window (days) to the target in `source.yml`:

```yaml
sources:
  - inputs: [festival-live, movies]
    targets:
      - name: festival
        filter: 'Group ~ ".*"'
        output: [{ type: xtream }]
        options:
          epg_output:
            vod_catchup:
              cine-plus-festival.test: 7
```

`festival-live` is an Xtream input. Match the live channel to `cine-plus-festival.test` in the XMLTV guide from
`epg.sources[].url`. `movies` can be an Xtream VOD input or a Jellyfin or Emby input. Use the published guide ID as the key.
Empty IDs and IDs with surrounding whitespace are rejected.
With `lowercase_ids: true`, write ASCII letters in lowercase. With `adopt_guide_id_case: false`, a playlist ID of
`festival.mix` still matches a guide key of `Festival.Mix`; neither output changes spelling. In this mode, do not
configure two keys differing only in ASCII case: the playlist alias would be ambiguous.
Adding a live channel to the target's `favourites` does not require a second
`vod_catchup` entry: the favourite has its own stream ID and bouquet visibility but uses the same guide.

On a mixed target with VOD catch-up, `/xmltv.php` serves the Xtream guide by default, regardless of output order.
M3U downloads include `output=m3u` in `url-tvg` and `x-tvg-url` to keep the provider's `catchup-id` values. If you
enter the guide URL into an M3U player by hand, append `&output=m3u` to the URL with your credentials.
The `output` query parameter selects `m3u` or `xtream`. If the selected view has no published guide, the endpoint
returns an empty guide instead of switching views. On targets without VOD catch-up, a request with no selector
still uses the first published guide.

On a target refresh, `<episode-num system="themoviedb.org">movie/1356670</episode-num>` matches a movie whose
catalogue TMDB ID is `1356670`. No TMDB API call or title search is involved. A programme without a movie ID
does not inherit one from a film scheduled at the same time. If several editions match, replay uses the first in
playlist order whose input still supplies VOD and that passes the user's bouquet and content filter. Unmatched
programmes stay in the guide. `get_live_streams` advertises an archive when at least one airing is playable for the
user. `get_simple_data_table` sets `has_archive: 1` only for ended, in-window airings when the user can access both the
live channel and its matched movie. If none are playable, the table starts at the current programme. The Xtream
XMLTV feed marks playable airings with `catchup-id` set to their start timestamp. Both `/timeshift/...` and `timeshift.php`
play the complete movie from its beginning. A channel configured for VOD replay does not fall back to the provider
archive if the local guide or replay is unavailable. For a failover group whose live playlist row cannot be read, a
request whose published guide ID is overridden to a `vod_catchup` ID still falls back to the provider archive when
the requested member (for a group or alias request: every member) does not carry that ID. Live playback is unchanged.

Use the table's `start_timestamp` or the XMLTV `catchup-id` for replay: both give the original start in Unix seconds
(UTC). The table's text `start` uses the user's EPG display time. A minute-only key prefers a programme starting in
that minute over one already in progress. Use the epoch if programmes start at different seconds in the same minute
or the clock repeats an hour. If the same start resolves to different visible editions, neither gets a replay marker.
`epg_request_timeshift` still adjusts provider requests, not local replays.

A live-only refresh can keep a previously published movie catalogue. If you remove a movie input from the target,
disable it, or set `skip_vod: true`, its films disappear from `get_vod_streams`. Categories with no remaining
visible movies disappear from `get_vod_categories` when the input is disabled or skipped, or when no movie input
remains. After you remove one of several movie inputs, unfiltered users still see the emptied categories until the
next refresh. A saved `/movie` URL for one of the removed films returns `404`; the retained catalogue is not deleted.
See [Mixer feed delivery](#mixer-feed-delivery) for how Mixer wires affect retained movies. If every target input
sets `skip_live: true`, the movies remain available through VOD, but the live channel no longer offers replay.

Older versions without `vod_catchup` cannot decode any EPG rows written by this binary, even when `vod_catchup` was
never enabled or no movie link is present. When downgrading, remove `vod_catchup` from the configuration if set and
restore the pre-upgrade guides or refresh the targets with the older binary.

#### Example Configuration

```yaml
epg:
  sources:
    - url: "auto" # Automatically generated provider XMLTV URL
      priority: -2 # High priority
      logo_override: true # Replaces provider logos with EPG icons

    - url: "http://localhost:3001/xmltv.php?epg_id=1"
      priority: -1

    - url: "http://localhost:3001/xmltv.php?epg_id=2"
      priority: 3

    - type: ics
      url: "https://files-f1.motorsportcalendars.com/f1-calendar_p1_p2_p3_qualifying_sprint_gp.ics"
      channel_id: "f1.calendar"
      channel_title: "Formula 1"
      priority: -10
      ics:
        timezone: "Europe/Budapest"
        event:
          title: "{summary}"
          description: "{description}"
          include_location: true
          include_categories: true
        dummy:
          enabled: true
          title: "No Formula 1 session"
          description: "There is currently no scheduled Formula 1 session."
          days_past: 1
          days_future: 30
          block_hours: 4
          min_gap_minutes: 1

  smart_match:
    enabled: true
    fuzzy_matching: true
    match_threshold: 80
    best_match_threshold: 99
    name_prefix: { suffix: "." }
    name_prefix_separator: [":", "|", "-"]
    strip: ["3840p", "uhd", "fhd", "hd", "sd", "4k", "plus", "raw"]
    normalize_regex: '[^a-zA-Z0-9\-]'
```

#### EPG Source Parameters (`sources`)

| Parameter           | Type   | Required | Default | Technical Impact & Background                                                                                                                                                                                          |
| :------------------ | :----- | :------: | :------ | :--------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **`type`**          | Enum   | No       | `xmltv` | Defines the source format. Supported values are `xmltv` and `ics`. Existing configurations without `type` are treated as `xmltv`.                                                                                      |
| **`url`**           | String | Yes      |         | The EPG source URL or local path. For XMLTV sources, use **`auto`** with Xtream inputs to automatically generate the native XMLTV URL using your credentials. For ICS sources, this points to an `.ics` calendar file. |
| **`priority`**      | Int    | No       | `0`     | Determines the lookup order. **Lower numbers have higher priority.** For example, `-2` is processed before `0`. Use negative numbers for primary sources.                                                              |
| **`logo_override`** | Bool   | No       | `false` | If set to `true`, channel logos from the provider are replaced by icons found in the EPG source. This mainly applies to XMLTV sources.                                                                                 |
| **`channel_id`**    | String | ICS only |         | Required for `type: ics`. Defines the generated XMLTV channel ID for the imported calendar. Playlist entries can reference this value through their EPG ID or receive it through Smart Match.                          |
| **`channel_title`** | String | No       |         | Optional display name for the generated ICS EPG channel. If omitted, `channel_id` is used as fallback. This value is also used as a Smart Match candidate.                                                             |
| **`match_names`**   | List   | No       | `[]`    | Optional additional names for matching the generated ICS channel to playlist entries. Useful when the playlist channel name differs from the calendar title, for example `F1`, `Formula One`, or `Formel 1`.           |
| **`ics`**           | Object | ICS only |         | Additional configuration for `type: ics`. See [ICS Calendar Source Parameters](#ics-calendar-source-parameters-ics).                                                                                                   |

#### Shared EPG downloads

Within one playlist update, Tuliprox downloads each EPG source only once when several inputs use the same URL, source
type, request method, headers and ICS size limit (for example one EPG service configured on many inputs). The other inputs get a
hard link of the downloaded file in their own cache directory, or a copy when a hard link is not possible. The input
`cache_duration` still applies first: an input with a fresh cached file does not download it again.

#### XMLTV Sources

XMLTV is the default source type. Existing configurations remain valid and do not need to be changed.

```yaml
epg:
  sources:
    - url: "auto"
      priority: -2
      logo_override: true

    - url: "https://example.org/xmltv.xml"
      priority: 0
```

The following configuration is equivalent:

```yaml
epg:
  sources:
    - type: xmltv
      url: "https://example.org/xmltv.xml"
      priority: 0
```

For Xtream inputs, `url: "auto"` automatically generates the provider's native XMLTV endpoint from the configured
input URL, username, and password.

The ICS-only fields `channel_id`, `channel_title`, `match_names`, and `ics` are rejected on `type: xmltv` sources. This
keeps accidental calendar settings from changing XMLTV download or runtime behavior.

#### ICS Calendar Sources

ICS sources import iCalendar files and convert their `VEVENT` entries into XMLTV-compatible programme entries.
Recurring events using `RRULE`, `RDATE`, or `EXDATE` are detected but not expanded yet; Tuliprox imports the base
`DTSTART`/`DTEND` occurrence and logs one aggregated warning per parsed source when such entries are present.

An ICS source creates exactly one virtual EPG channel. It does **not** create a playlist channel or stream. The generated
`channel_id` must therefore be assigned to an existing playlist entry by one of the following mechanisms:

* the playlist entry already uses the same EPG ID,
* a mapper rule assigns the EPG ID,
* Smart Match matches the playlist channel name against `channel_id`, `channel_title`, or `match_names`.

The generated programmes are written into the regular XMLTV output. M3U and Xtream use the same internal
`epg_channel_id` assignment, so the same `channel_id` works for both output formats. If an Xtream provider supplies a valid
but unwanted EPG ID, use a mapping rule to overwrite the stream's EPG ID with the ICS `channel_id`.

Example using the public Formula 1 calendar:

```yaml
epg:
  sources:
    - type: ics
      url: "https://files-f1.motorsportcalendars.com/f1-calendar_p1_p2_p3_qualifying_sprint_gp.ics"
      channel_id: "f1.calendar"
      channel_title: "Formula 1"
      priority: -10
      match_names:
        - "F1"
        - "Formula One"
        - "Formel 1"
      ics:
        timezone: "Europe/Budapest"
        event:
          title: "{summary}"
          description: "{description}"
          include_location: true
          include_categories: true
        dummy:
          enabled: true
          title: "No Formula 1 session"
          description: "There is currently no scheduled Formula 1 session."
          days_past: 1
          days_future: 30
          block_hours: 4
          min_gap_minutes: 1
```

Match the input channel to the generated EPG channel ID (`f1.calendar`). If the target publishes M3U, the generated
playlist entry shows that ID as `tvg-id`:

```m3u
#EXTINF:-1 tvg-id="f1.calendar" tvg-name="Formula 1",Formula 1
http://example.org/live/f1/index.m3u8
```

Alternatively, Smart Match can match playlist names such as `Formula 1`, `F1`, or `Formel 1` when the corresponding
values are configured through `channel_title` or `match_names`.

#### ICS Calendar Source Parameters (`ics`)

| Parameter                    | Type   | Required | Default    | Technical Impact & Background                                                                                                                                  |
| :--------------------------- | :----- | :------: | :--------- | :------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **`timezone`**               | String | No       | `UTC`      | Fallback timezone for floating ICS timestamps and the local dummy block calculation. Use an IANA zone such as `Europe/Budapest`, `UTC`, or `America/New_York`. |
| **`event`**                  | Object | No       |            | Controls how calendar events are mapped to programme title and description. See [ICS Event Mapping](#ics-event-mapping-event).                                 |
| **`dummy`**                  | Object | No       |            | Controls optional gap filling with generated dummy programme entries. See [ICS Dummy Gap Filling](#ics-dummy-gap-filling-dummy).                               |
| **`include_cancelled`**      | Bool   | No       | `false`    | If set to `true`, calendar events with `STATUS:CANCELLED` are imported. By default, cancelled events are skipped.                                              |
| **`max_events`**             | Int    | No       | `50000`    | Safety budget for encountered `VEVENT` blocks, including invalid or skipped events. Parsing stops when the budget is exhausted. Hard cap: `200000`.            |
| **`max_download_bytes`**     | Int    | No       | `10485760` | Maximum downloaded ICS size in bytes. The default is 10 MiB. Hard cap: `52428800` (50 MiB).                                                                    |
| **`max_decompressed_bytes`** | Int    | No       | `20971520` | Maximum decompressed ICS size in bytes. The default is 20 MiB. Hard cap: `104857600` (100 MiB).                                                                |

`timezone` must be a valid IANA timezone known to Tuliprox, for example `UTC`, `Europe/Budapest`, or
`America/New_York`.

#### ICS Event Mapping (`event`)

The `event` block controls how ICS `VEVENT` properties are converted into EPG programme fields.

```yaml
ics:
  event:
    title: "{summary}"
    description: "{description}"
    include_location: true
    include_categories: true
```

| Parameter                | Type   | Required | Default         | Technical Impact & Background                                                           |
| :----------------------- | :----- | :------: | :-------------- | :-------------------------------------------------------------------------------------- |
| **`title`**              | String | No       | `{summary}`     | Template used for the generated programme title.                                        |
| **`description`**        | String | No       | `{description}` | Template used for the generated programme description.                                  |
| **`include_location`**   | Bool   | No       | `false`         | Appends the ICS `LOCATION` value to the generated programme description when available. |
| **`include_categories`** | Bool   | No       | `false`         | Appends ICS `CATEGORIES` to the generated programme description when available.         |

Supported template variables:

| Variable            | Description                                       |
| :------------------ | :------------------------------------------------ |
| **`{summary}`**     | The ICS `SUMMARY` value. Usually the event title. |
| **`{description}`** | The ICS `DESCRIPTION` value.                      |
| **`{location}`**    | The ICS `LOCATION` value.                         |
| **`{categories}`**  | The ICS `CATEGORIES` value.                       |
| **`{uid}`**         | The ICS `UID` value.                              |
| **`{start}`**       | The localized event start time.                   |
| **`{end}`**         | The localized event end time.                     |

Example:

```yaml
ics:
  event:
    title: "Formula 1: {summary}"
    description: "{description}"
    include_location: true
    include_categories: true
```

#### ICS Time Handling

Tuliprox converts all imported calendar events into the internal EPG time format.

Supported ICS time forms:

| ICS Time Form                              | Behavior                                                               |
| :----------------------------------------- | :--------------------------------------------------------------------- |
| `DTSTART:20260306T123000Z`                 | Treated as UTC.                                                        |
| `DTSTART;TZID=Europe/Berlin:20260306T1230` | Interpreted in the specified `TZID` timezone and converted internally. |
| `DTSTART:20260306T123000`                  | Treated as a floating timestamp and interpreted using `ics.timezone`.  |
| `DTSTART;VALUE=DATE:20260306`              | All-day events. These are ignored.                                     |

For regular programme entries, an ICS event must provide a valid start and end time. `DTEND` is preferred. If `DTEND`
is missing, Tuliprox may use `DURATION` when present. Events without a usable end time are skipped. For template
variables, `{start}` and `{end}` are formatted consistently; when `DURATION` supplies the end time, `{end}` uses the
same display timezone as `DTSTART`.

#### ICS Dummy Gap Filling (`dummy`)

ICS calendars often only contain real events, for example race sessions, meetings, or special broadcasts. This may leave
large gaps in the EPG. The optional dummy gap filler can create placeholder programmes for these gaps.

Dummy entries are generated in local day blocks. By default, the block size is 4 hours:

```text
00:00 - 04:00
04:00 - 08:00
08:00 - 12:00
12:00 - 16:00
16:00 - 20:00
20:00 - 24:00
```

Example:

```yaml
ics:
  timezone: "UTC"
  dummy:
    enabled: true
    title: "No Formula 1 session"
    description: "There is currently no scheduled Formula 1 session."
    days_past: 1
    days_future: 30
    block_hours: 4
    min_gap_minutes: 1
```

| Parameter             | Type   | Required | Default              | Technical Impact & Background                                                                                                                                      |
| :-------------------- | :----- | :------: | :------------------- | :----------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **`enabled`**         | Bool   | No       | `false`              | Enables generation of dummy programme entries for gaps without real events.                                                                                        |
| **`title`**           | String | No       | `No programme entry` | Programme title for generated dummy entries.                                                                                                                       |
| **`description`**     | String | No       | empty                | Programme description for generated dummy entries.                                                                                                                 |
| **`days_past`**       | Int    | No       | `1`                  | Number of days before the current day for which dummy entries are generated.                                                                                       |
| **`days_future`**     | Int    | No       | `14`                 | Number of days after the current day for which dummy entries are generated.                                                                                        |
| **`block_hours`**     | Int    | No       | `4`                  | Size of the local dummy blocks in hours. The value must divide 24 evenly. For example: `1`, `2`, `3`, `4`, `6`, `8`, or `12`.                                      |
| **`min_gap_minutes`** | Int    | No       | `1`                  | Minimum gap length required to generate a dummy entry. Smaller gaps are ignored to avoid tiny placeholder programmes caused by second-level timestamp differences. |

Dummy entries never replace real programme entries. They only fill uncovered time ranges.

`days_past` is capped at `30`; `days_future` is capped at `366`. Dummy titles use the same length cap as event summaries
and dummy descriptions use the same length cap as event descriptions.

Example with one real event from `03:30` to `05:00`:

```text
00:00 - 03:30  No Formula 1 session
03:30 - 05:00  Real calendar event
05:00 - 08:00  No Formula 1 session
08:00 - 12:00  No Formula 1 session
...
```

Example with an event aligned to a block boundary:

```text
00:00 - 04:00  No Formula 1 session
04:00 - 06:00  Real calendar event
06:00 - 08:00  No Formula 1 session
08:00 - 12:00  No Formula 1 session
...
```

If two events are adjacent, no dummy programme is inserted between them:

```text
10:00 - 11:00  Real calendar event
11:00 - 12:00  Real calendar event
12:00 - 16:00  No Formula 1 session
```

Dummy block boundaries are calculated in `ics.timezone`. Around daylight saving time changes, the local block labels
remain stable, for example `00:00 - 04:00`, `04:00 - 08:00`, and so on, while the corresponding UTC duration may differ.
If a local boundary does not exist during a spring-forward transition, it maps to the first real instant after the gap.
If a boundary is ambiguous during a fall-back transition, the earlier occurrence is used. Any resulting zero-length or
negative UTC interval is omitted, so generated dummy programmes remain ordered, non-overlapping, and continuous over
the real local day.

#### ICS Download and Security Notes

ICS sources use the same download infrastructure as playlist and XMLTV EPG downloads. This means that input-level
headers, disabled headers, default user-agent handling, cache handling, retry behavior, provider failover, and sanitized
error logging are applied consistently.

Supported URL forms for ICS sources:

| URL Form         | Description                                                               |
| :--------------- | :------------------------------------------------------------------------ |
| `https://...`    | Recommended for remote calendar files.                                    |
| `http://...`     | Supported when explicitly needed.                                         |
| `webcal://...`   | Normalized internally to `https://...`.                                   |
| `provider://...` | Uses a configured Tuliprox provider failover definition.                  |
| `file://...`     | Reads a local calendar file from the host filesystem.                     |
| local path       | Reads a local relative or absolute file path, subject to path validation. |

Unsupported or unsafe schemes such as `data:`, `ftp:`, `gopher:`, `javascript:`, `mailto:`, or `ssh:` are rejected.

Tuliprox does not load external resources referenced inside the ICS file. Fields such as `ATTACH`, `URL`, `ORGANIZER`,
`ATTENDEE`, or `IMAGE` are treated as metadata only and must not trigger additional network requests.

To protect the server, ICS imports are bounded by safety limits such as maximum download size and maximum event count.
Sensitive request data, such as credentials and authorization headers, is sanitized in logs and error messages.

Additional parser limits are enforced regardless of the configured values:

| Limit                                | Hard Cap                              |
| :----------------------------------- | :------------------------------------ |
| Physical or unfolded ICS line length | 128 KiB                               |
| Properties per `VEVENT`              | 256                                   |
| Imported `SUMMARY` text              | 4 KiB, truncated at a UTF-8 boundary  |
| Imported `DESCRIPTION` text          | 64 KiB, truncated at a UTF-8 boundary |

If the file itself is unreadable, too large, not valid UTF-8, violates the line-length limit, or does not contain one
complete, correctly nested `VCALENDAR` envelope, the source fails. A correctly wrapped calendar without events is
valid. If a single `VEVENT` inside that envelope is malformed, has too many properties, has an unknown event `TZID`, or
lacks a usable
`DTSTART`/`DTEND`/`DURATION`, that event is skipped and the remaining events continue to be imported. The Web UI EPG
preview uses the same merged output behavior as the client XMLTV output, including ICS dummy gap filling. If a cached
`.ics` file cannot be parsed in preview, Tuliprox ignores the cached file and downloads the source again through the
normal EPG download path.

The graphical source editor currently preserves existing ICS fields when editing an input, but full creation and editing
of every ICS-specific field is YAML-first. Configure new ICS sources in `source.yml`.

#### Smart Match Parameters (`smart_match`)

The fuzzy matching logic attempts to "guess" the EPG ID by generating search keys based on the channel name.

For XMLTV sources, Tuliprox uses the channel IDs, the display names and the channel numbers (`<lcn>`) from the XMLTV
file.

For ICS sources, Tuliprox uses the generated virtual channel metadata:

* `channel_id`
* `channel_title`
* `match_names`

| Parameter               | Type   | Default            | Technical Impact                                                                                                     |
| :---------------------- | :----- | :----------------- | :------------------------------------------------------------------------------------------------------------------- |
| `enabled`               | Bool   | `false`            | Activates the Smart Match engine for streams without a fixed `tvg-id`.                                               |
| `fuzzy_matching`        | Bool   | `false`            | Fallback to phonetic and Jaro-Winkler similarity matching if exact ID match fails.                                   |
| `match_threshold`       | Int    | `80`               | Minimum similarity score (10-100) required to accept a fuzzy match.                                                  |
| `best_match_threshold`  | Int    | `95`               | Minimum score for the strict fallback used when phonetic keys differ.                                                |
| `name_prefix`           | Object | `ignore`           | Options: `ignore`, `suffix`, `prefix`. For `suffix`/`prefix`, a concat string (e.g., `{ suffix: "." }`) is required. |
| `name_prefix_separator` | List   | `[':', '\|', '-']` | Characters used by providers to delimit country codes (e.g., `US:`, `FR\|`).                                         |
| `strip`                 | List   | *(quality tags)*   | Resolution, codec and frame-rate markers stripped as complete terms before matching.                                 |
| `normalize_regex`       | String | `[^a-zA-Z0-9._\-]` | Default pattern preserving the separators commonly found in XMLTV channel IDs.                                       |

When upgrading, an explicitly configured legacy pattern such as `[^a-zA-Z0-9\-]` remains unchanged and continues to
remove periods and underscores. Remove that override or set `[^a-zA-Z0-9._\-]` to adopt the new default behavior.

#### How Smart-Matching works

If a stream is missing the `tvg-id`, Tuliprox performs the following steps:

1. **Normalization:** The channel name (e.g., `US: HBO HD 4K`) is processed.
2. **Prefix Extraction:** Using `name_prefix_separator`, Tuliprox identifies `:` and splits the name. It recognizes `US`
   as the country prefix.
3. **Cleaning:** It strips terms defined in `strip` ("4K", "HD") and applies the `normalize_regex`. The core name
   becomes `hbo`.
4. **Reconstruction:** Using `name_prefix.suffix` (`.`), the country code is appended to the name. The target search key
   becomes `hbo.us`.
5. **Channel Number:** A guide channel that publishes `<lcn>` is offered to the playlist channels that state the same
   number, which is how sub-channels such as `5.1`, `5.2` and `5.3` are told apart even when they share a display name.
   The number is read from the tuner stream URL (`.../auto/v5.2`), the form the `HDHomeRun` HTTP API publishes. It is
   deliberately not read from a title (`5 USA` is not channel 5) or from `chno` (the numbering stage overwrites it with
   the output position), and it never passes through `normalize_regex`: a pattern without a dot would turn `5.2` into
   `52`. An exact name match and a valid existing `tvg-id` still take precedence, but the number outranks a fuzzy name
   guess — sub-channels share the call sign of their main station, which is exactly where fuzzy matching fails.
6. **Exact Matching:** Normalized XMLTV IDs and display names are checked first. Source priority resolves duplicate
   exact candidates. Quality variants sharing one normalized name can reuse a populated direct ID.
7. **Fuzzy Matching:** When enabled, the engine scores every candidate in the matching **Double Metaphone** bucket and
   keeps the globally best result rather than the first acceptable result. If the phonetic lookup yields nothing, a
   same-initial fallback is allowed only at `best_match_threshold`.
8. **Safety Checks:** Numeric signatures must agree (`TF1` cannot match `TF1+1`), tied candidates are rejected, and
   low-confidence candidates must beat the runner-up by a minimum margin. Explicit XMLTV ID country suffixes prevent
   cross-country matches, and decorative playlist separators are ignored.
9. **Programme Validation:** A channel declaration without programmes is not treated as a successful guide match.
   Tuliprox keeps ranked alternatives while parsing and selects the best candidate that actually contributes programme
   data. Existing IDs with no programmes can therefore be replaced by a populated, semantically compatible candidate.
   ICS channels with an enabled dummy policy also count as populated.

At `debug` level, each processed input emits one `Smart EPG summary` with the number of live channels whose original ID
was valid, whose ID was assigned by Smart Match, or which remained unresolved. Inputs that publish channel numbers add
a `Smart EPG channel numbers` line with how many resolved that way and how many were claimed by more than one guide
channel.

A channel number that two guide channels claim resolves to neither, exactly as with an ambiguous name: no EPG is
preferred over another channel's EPG.

For an ICS source, the generated EPG channel participates in the same matching process. For example, this configuration:

```yaml
epg:
  sources:
    - type: ics
      url: "https://files-f1.motorsportcalendars.com/f1-calendar_p1_p2_p3_qualifying_sprint_gp.ics"
      channel_id: "f1.calendar"
      channel_title: "Formula 1"
      match_names:
        - "F1"
        - "Formel 1"
```

can match playlist channel names such as:

```text
Formula 1
F1
Formel 1
```

> **Note:** Lower `match_threshold` values increase the chance of EPG assignment but may lead to incorrect matches for
> channels with very similar names.

---

### 2.4 Provider Aliases (`aliases` & `batch://`)

Tuliprox allows you to pool multiple subscriptions from the same provider into a single logical source.
By merging these "aliases," Tuliprox tracks connection availability across all accounts, ensuring that if one
subscription is at its limit,
the next available connection from the pool is used.

#### Xtream mirror URLs and accounts

Use `aliases` for an ordered list of alternate HTTP(S) base URLs, and `accounts` for additional Xtream logins.
Keep `url`, `username`, and `password` on the input for the primary login. The alternate URLs must not include
credentials, a query, or a fragment. Use only authorized mirrors of the same provider with matching catalog IDs.
Listing a URL does not add an account or a connection slot. For an eligible account, catalog and proxied stream
opens try the primary URL before its configured mirrors. A DNS or connection failure, or an opening timeout,
can advance to the next mirror; an upstream HTTP status is not a transport failure. Redirect playback remains
client-side and cannot retry a connection failure after the redirect.

Each additional account's explicit `max_connections` takes precedence. Without it, the server starts with one slot
and uses a positive limit reported by `player_api.php` when the scheduled account query obtains one. The discovered
limit updates runtime admission, not the `source.yml` setting. Limits and reservations are shared across the
account's mirrors.

```yaml
inputs:
  - type: xtream
    name: my_provider
    url: https://primary.example.invalid
    username: primary
    password: example-password
    aliases:
      - https://mirror.example.invalid
    accounts:
      - username: spare
        password: example-password
        max_connections: 2
```

Existing YAML alias objects still load. Saving Sources in the Source Editor converts those objects to `accounts`
with an explicit account `url` and keeps their name, limit, priority, expiration, and enabled state. The migrated
primary account is restricted to the input's primary URL by `primary_account_only: true`. Loading a file does not
rewrite it, and CSV-backed batches retain their CSV format.

#### Legacy YAML alias objects

Legacy aliases are used for a small number of fixed accounts. Note that in YAML, `max_connections: 0` signifies "unlimited,"
which is the default setting.

```yaml
inputs:
  - type: xtream
    name: my_provider # Mandatory: Used for stable UUID generation
    url: 'http://provider.net'
    username: sub_1
    password: pw1
    max_connections: 1
    aliases:
      - name: my_provider_2
        url: 'http://provider.net'
        username: sub_2
        password: pw2
        priority: 1
        max_connections: 2
        exp_date: "2028-11-30 12:00:00"
        enabled: true
```

**Result:** Tuliprox treats this as a single provider source with a total pool of 1 + 2 = **3** concurrent connections.

**Main fields and aliases.** Without aliases, `url`, `username` and `password` of the input are mandatory. With
aliases you can leave all three empty: the input then works like a batch input, and its first enabled alias becomes
the main account. If you fill in `url`, `username` and `password` are mandatory again; a partly filled main account is
rejected.

#### YAML Alias Fields

Alias entries use the same effective connection attributes as a normal input account. The input-level `headers`,
`epg`, `options`, `persist`, `method`, `panel_api`, `cache_duration`, and provider failover settings remain inherited
from the parent input; the alias fields below override the concrete account/connection identity.

| Parameter         | Type   | Required | Default | Technical Impact & Details                                                                                                                                                |
| :---------------- | :----- | :------: | :------ | :------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `id`              | Int    | No       |         | Internal/generated alias ID. Normally omit this; Tuliprox assigns IDs from the input/alias order during config preparation.                                               |
| `name`            | String | Yes      |         | Unique alias name. Used for stable playlist UUID generation and consistent channel numbering across updates.                                                              |
| `url`             | String | Yes      |         | Xtream provider base URL or `provider://<name>` reference.                                                                                                                |
| `username`        | String | Yes      |         | Xtream account username.                                                                                                                                                  |
| `password`        | String | Yes      |         | Xtream account password.                                                                                                                                                  |
| `priority`        | Int    | No       | `0`     | Connection selection priority for this alias. Lower numbers have higher priority; negative numbers are allowed.                                                           |
| `max_connections` | Int    | No       | `0`     | Allowed concurrent streams for this alias. In YAML, `0` means unlimited/no explicit limit.                                                                                |
| `exp_date`        | Mixed  | No       |         | Account expiration. Supports `"YYYY-MM-DD HH:MM:SS"` interpreted as UTC or Unix timestamps in seconds. Xtream dates participate in the automatic refresh described below. |
| `enabled`         | Bool   | No       | `true`  | If `false`, this alias is ignored when Tuliprox builds the usable connection pool.                                                                                        |

#### Playlist Account Selection

A playlist update downloads with the input's own account. Tuliprox skips it when it is disabled or its `exp_date` has
passed, and uses the first enabled alias that has not expired instead.

For Xtream inputs, the update logs in before the download. When the provider refuses the account, the same update
continues with the next usable alias. The provider refuses an account when it reports it as blocked (for example
banned or disabled) or expired, or when it answers the login with HTTP 401 or 403. Each account is logged in at most
once per update, and only after the account before it was refused. An alias with the same URL, username and password
as a refused account is skipped. An unreachable provider, a server error or any other HTTP status does not switch to
an alias: every account of that provider would fail the same way.

#### Automatic Xtream Expiration Refresh

In server mode, Tuliprox runs an autonomous task that refreshes expiration dates for enabled Xtream inputs and aliases.
It calls the account's standard `player_api.php` endpoint with the configured URL, username, and password. This does not
require a reseller Panel API key and continues to work when `panel_api` provisioning is absent or disabled.

To limit provider traffic and avoid bans, the task uses these fixed rules:

* Accounts without an expiration date, or whose expiration is at most three days away, are eligible for refresh.
* An eligible account is queried at most once every 24 hours.
* Requests to accounts belonging to the same configured panel, including aliases, are spaced at least five minutes
  apart.
* Transport errors, HTTP 403/429 responses, and server errors put the complete panel into a six-hour cooldown.

Successful non-expired updates are collected for up to 15 minutes and then persisted as a batch. An expiration date at
or before the current time is persisted immediately and the account is set to `enabled: false`. Disabled accounts are
not queried and are not re-enabled automatically.

Tuliprox updates the main source YAML and local `xtream_batch` alias CSV files in place. Before changing either file it
creates a timestamped copy in `backup_dir`; CSV comments, column order, unknown columns, and environment placeholders
are preserved. The in-memory source configuration is refreshed once per persisted batch, without triggering a second
reload for Tuliprox's own file write.

Throttle and pending-batch state is stored in `{storage_dir}/xtream_expiry_state.json`, so restarts do not reset request
limits or discard already fetched expiration dates. The intervals above are currently fixed and have no configuration
keys.

---

#### Batch CSV Offloading (`batch://`)

For managing dozens or hundreds of accounts, Tuliprox supports offloading alias definitions to local CSV files using the
`batch://` scheme.

| Scheme                   | Description                    |
| :----------------------- | :----------------------------- |
| `batch://./file.csv`     | Relative path to the CSV file. |
| `batch:///path/file.csv` | Absolute path to the CSV file. |

> A `batch://` URL points to a local file, not an HTTP endpoint or a `file://` or `provider://` URI. Do not set
> `username` or `password` on the parent of a CSV-backed batch. To use YAML instead of a CSV, leave the parent URL
> and credentials empty and list the accounts under `aliases`.

#### Batch CSV Formats

Batch files use a semicolon (`;`) as a separator. Unlike standard YAML config, the default for `max_connections` in CSV
files is **1**.

##### `XtreamBatch`

Used for Xtream Codes API accounts.

```yaml
inputs:
  - type: xtream_batch
    name: my_provider
    url: 'batch://./config/xtream_aliases.csv'
```

**CSV structure** (see the shipped `config/xtream_aliases.csv`; use a private copy for real credentials):

```csv
#name;username;password;url;max_connections;priority;exp_date;enabled
example_account_1;example_user_1;example_password_1;https://provider.example.invalid:8443;1;0;;true
example_account_2;example_user_2;example_password_2;https://provider.example.invalid:8443;1;1;;true
```

#### Field Specifications

| Parameter             | Technical Impact & Details                                                                                                                                                                                                                         |
| :-------------------- | :------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **`url`**             | Xtream provider base URL. Required in CSV rows.                                                                                                                                                                                                    |
| **`name`**            | **Crucial:** The first alias is automatically renamed with the `name` from the input definition (e.g., `my_provider_1` gets `my_provider`). This is necessary for stable playlist UUID generation and consistent channel numbering across updates. |
| **`username`**        | Xtream account username.                                                                                                                                                                                                                           |
| **`password`**        | Xtream account password.                                                                                                                                                                                                                           |
| **`max_connections`** | Defines allowed concurrent streams. Default in CSV is **1**.                                                                                                                                                                                       |
| **`priority`**        | Lower numbers = higher priority. `0` is higher than `1`. Negative numbers (e.g., `-1`) are allowed for top-tier priority. Items with the lowest values are processed first.                                                                        |
| **`exp_date`**        | Account expiration. Supports `"YYYY-MM-DD HH:MM:SS"` interpreted as UTC or Unix timestamps in seconds. Used for auto-cleanup or Panel API sync.                                                                                                    |
| **`enabled`**         | Enables/disables a CSV alias row. Empty values, `1`, `t`, and `true` are treated as enabled; `0`, `f`, or `false` disable the alias.                                                                                                               |

---

### 2.6 Provider Panel API (`panel_api`)

An Xtream input can optionally interface with its provider's reseller panel API to automate account lifecycle management.
This allows the system to fetch credit balances, sync expiration dates, and automatically provision or renew alias
accounts based on demand.

> **Important:** Panel API accounts are managed as individual connections/aliases. The example `type` query parameter
> is reseller-specific, not an input or output type. Set it to your reseller's Xtream account parameter value, or remove
> it if your reseller does not require it.
> Tuliprox does **not** assume unlimited provider access; each alias consumes a slot or credit according to your
> provider's rules.

```yaml
    panel_api:
      url: https://panel.example.invalid/api.php
      api_key: "${env:PANEL_API_KEY}"
      credits: "0.0" # Persisted credit balance, updated via account_info
      provisioning:
        timeout_sec: 65
        method: GET           # Probe method (HEAD, GET, or POST)
        probe_interval_sec: 10
        cooldown_sec: 120     # Wait time after successful probe for DB finalization
        offset: 12h           # Pre-expiry window (e.g., 15m, 5h, 1d)
      alias_pool:
        size: { min: auto, max: auto }
        remove_expired: true
      query_parameter:
        account_info: # Executed on boot/update to fetch credits
          - { key: action, value: account_info }
          - { key: api_key, value: auto }
        client_info: # Mandatory for syncing exp_date
          - { key: action, value: client_info }
          - { key: username, value: auto }
          - { key: password, value: auto }
          - { key: api_key, value: auto }
        client_new: # Create an account
          - { key: action, value: new }
          - { key: type, value: "${env:PANEL_ACCOUNT_TYPE}" }
          - { key: sub, value: '1' }
          - { key: api_key, value: auto }
        client_renew: # Renew an account
          - { key: action, value: renew }
          - { key: type, value: "${env:PANEL_ACCOUNT_TYPE}" }
          - { key: username, value: auto }
          - { key: password, value: auto }
          - { key: sub, value: '1' }
          - { key: api_key, value: auto }
        client_adult_content: # Optional: Unlock adult content after new/renew
          - { key: action, value: adult_content }
          - { key: username, value: auto }
          - { key: password, value: auto }
          - { key: api_key, value: auto }
```

---

#### Configuration Parameters

| Block / Parameter  | Type   | Default | Technical Impact & Background                                                                                                                                |
| :----------------- | :----- | :------ | :----------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `url`              | String |         | The base endpoint for the provider's reseller API.                                                                                                           |
| `api_key`          | String |         | Your reseller administrative key.                                                                                                                            |
| **`alias_pool`**   | Object |         | Controls the lifecycle of active aliases.                                                                                                                    |
| ↳ `size.min`       | Mixed  | `1`     | Min accounts to keep. `number` or `auto`. If `auto`, it uses the count of enabled Tuliprox users (Active/Trial, not expired) mapped to this input's targets. |
| ↳ `size.max`       | Mixed  | `1`     | Upper bound for aliases. If `auto`, checks are triggered upon user add/update.                                                                               |
| ↳ `remove_expired` | Bool   | `false` | If `true`, removes expired accounts from `source.yml` or batch CSVs during boot/update. (The root input is never removed).                                   |
| **`provisioning`** | Object |         | Verification and renewal logic.                                                                                                                              |
| ↳ `offset`         | String | `None`  | Pre-expiry window. If `now + offset > exp_date`, Tuliprox fires `client_renew` (falls back to `client_new`).                                                 |
| ↳ `timeout_sec`    | Int    | `65`    | Max wait time for probing a new account before continuing boot/update.                                                                                       |
| ↳ `method`         | Enum   | `HEAD`  | HTTP method for probes (`HEAD`, `GET`, `POST`).                                                                                                              |
| ↳ `cooldown_sec`   | Int    | `0`     | Extra wait time after a successful probe to mitigate 5XX errors during provider provisioning.                                                                |

---

#### Runtime Logic & Dynamic Values (`auto`)

The keyword `auto` acts as a placeholder for Tuliprox to inject runtime values dynamically into query parameters:

* **`api_key: auto`**: Replaced by `panel_api.api_key`.
* **`username / password: auto`**: Replaced by the specific credentials of the account being queried, renewed, or
  probed.

#### Response Evaluation & Fallback Logic

Tuliprox processes all Panel API responses as JSON and strictly requires `status: true`.

* **`account_info`**: Extracts the `credits` field and persists it. Uses root input credentials if `auto` is specified.
* **`client_info`**: Syncs the `expire` field, normalizing the timestamp/date to UTC.
* **`client_new`**: Attempts to extract `username` and `password` directly.
  * **Fallback:** If fields are missing, Tuliprox parses a `url` field within the JSON response to extract credentials
    from the query string.
  * Failure to derive credentials results in a failed operation and no alias persistence.
* **`client_renew`**: Updates the expiration date without modifying existing credentials.
* **`client_adult_content`**: Optionally executed after `client_new` or `client_renew` to toggle adult content settings
  on the provider side. Requires `status: true` for success.

---

<a id="27-media-server-inputs-plex-emby-jellyfin-silo"></a>

### 2.7 Media server inputs (`jellyfin`, `emby`)

Inputs of `type: jellyfin` or `type: emby` import the movie and TV libraries you select from a media
server into the playlist, so they can be mapped, filtered and published through targets like any other input. The
server stays the owner of the files: Tuliprox does not copy media, it proxies **direct play** on demand.

Both types share the `media_server` block and the rules below. A media server input must not use `aliases`,
`epg`, `panel_api` or `provider` failover definitions, and its `url` must not use the `batch://` or `provider://`
schemes. The `media_server` block and at least one entry in `media_server.libraries` are mandatory.

#### The `media_server` block

Unknown keys inside `media_server` are rejected while loading the configuration.

| Field                           | Type   | Required  | Default | Description                                                                                                                                  |
| :------------------------------ | :----- | :-------- | :------ | :------------------------------------------------------------------------------------------------------------------------------------------- |
| `libraries`                     | List   | Yes       |         | Libraries to import. Each entry is a library name or an object (see [Library selectors](#library-selectors)). Empty entries are rejected.    |
| `token`                         | String | See below |         | Access token sent as `X-Emby-Token` for Emby or in the `Authorization: MediaBrowser` header for Jellyfin.                                    |
| `api_key`                       | String | See below |         | Server API key. It is sent exactly like `token` (never as a `?api_key=` query parameter). Ignored when `token` is set.                       |
| `user_id`                       | String | No        |         | User whose library views and items are listed. Required for non-admin tokens on Emby/Jellyfin (see [Emby and Jellyfin](#emby-and-jellyfin)). |
| `catalog.page_size`             | Int    | No        | `100`   | Items requested per page. Must be greater than `0`.                                                                                          |
| `catalog.request_delay_ms`      | Int    | No        | `250`   | Pause in milliseconds between two catalog page requests, to keep the load on the server low.                                                 |
| `catalog.include_media_sources` | Bool   | No        | `true`  | Request `MediaSources` to pick the file to play and to fill container, codec, bitrate and duration. See [Playback](#media-server-playback).  |

#### Credentials per server type

Input-level `url`, `username` and `password` sit next to `media_server`, not inside it.

##### Emby and Jellyfin

`url` is mandatory. The server URL may carry a path prefix, for example `https://media.example.invalid/jellyfin` or
`http://192.0.2.10:8096/emby`; the prefix is kept for every request, with or without a trailing slash.

Credentials are resolved in this order, the first one present wins:

1. `media_server.token`
2. `media_server.api_key`
3. Login with the input's `username` and `password` (`POST /Users/AuthenticateByName`).

At least one of them is mandatory. A configured `token` or `api_key` is used as is; if the server rejects it
(`401`), the update fails with an authentication error. A token obtained by login is kept in a process-wide session
that is shared by every request of the same input, so concurrent playback and refreshes log in only once. If the
server invalidates that token (expired session, server restart), the next request logs in again once and is
retried. The device identity sent to the server is derived from the input name and user name, so a restart of
Tuliprox replaces its previous session on the server instead of adding a new device.

| Server   | How the token is sent                                                                              |
| :------- | :------------------------------------------------------------------------------------------------- |
| Emby     | `X-Emby-Token` header, with the client identity in `X-Emby-Authorization`.                         |
| Jellyfin | Only `Authorization: MediaBrowser Client=..., Device=..., DeviceId=..., Version=..., Token="..."`. |

Jellyfin requests never carry `X-Emby-Token`, `X-MediaBrowser-Token`, `X-Emby-Authorization` or an `api_key` query
parameter. These legacy authentication methods are deprecated since Jellyfin 10.11 and removed in Jellyfin 12.0, so
imports keep working there. The token is never placed in a URL.

`user_id` decides which library list is used:

* **With a user** (`user_id` configured, or the user returned by the login): the libraries visible to that user are
  listed and items are requested in the context of that user. A configured `user_id` takes precedence over the
  user returned by the login.
* **Without a user** (`token` or `api_key` and no `user_id`): the server-wide library list
  (`/Library/VirtualFolders`) is used. This requires an administrator token or API key. A non-admin token fails
  with an authentication error; set `user_id` to the user that owns the token in that case.

#### Library selectors

`libraries` lists what to import. Each entry is either a plain library name or an object:

```yaml
libraries:
  - Movies                       # by name
  - id: LIBRARY_ID               # by stable library ID
    kind: tvshows
```

* A plain string, or `name`, matches the library title exactly (case-sensitive, surrounding spaces ignored).
* `id` and `key` are interchangeable and match the library's stable identifier. If several of `id`, `key` and `name`
  are given, a library matching any of them is selected.
* `kind` (`movies` or `tvshows`, aliases `shows` and `series`) additionally requires the library to be of that
  kind. A library of another kind does not match.
* Every selector must resolve to exactly one library: no match fails the update (`selected library was not
  visible`), several matches fail it (`selected library name was ambiguous`). Use `id` to disambiguate.

Only **movies** (`movies`) and **TV shows** (`tvshows`) libraries are imported. A selected library of any other type,
such as `mixed`, `boxsets`, `music` or `homevideos`, is skipped and nothing is imported from it. Emby/Jellyfin collections
(BoxSets) are not imported as collections; their members appear through their own library.

#### What is imported

For Emby and Jellyfin the import reads, per selected library:

* **Movies** and, for TV libraries, **series**, **seasons** and **episodes**, with title, year, release date,
  provider ids (TMDB, IMDb, TVDB), summary, genres, studio or network, content and audience rating, cast and crew,
  and, when `catalog.include_media_sources` is enabled, container, codec, resolution, bitrate and duration.
* The **primary image** of every item that has one.
* Every library becomes its own playlist group named after the library (for example `Movies 1`, `Movies 2`), so it
  appears as a separate category in Xtream, M3U and all other outputs. Libraries with the same name on one input are
  merged into one group. Items of libraries not present in the catalog fall back to `Media Server Movies` /
  `Media Server Series`.

Items are skipped or marked as follows:

* Missing episodes and movies (`LocationType: Virtual`, items the server knows but has no file for) are not
  imported.
* Items without a name are imported with a generic title such as `Jellyfin Movie`; items without an id are skipped.
* Items whose media sources are all remote (`Protocol` other than `File`, `IsRemote`, or `.strm` entries) are
  imported but not playable: Tuliprox does not proxy them, which also prevents a server library that is fed by
  Tuliprox's own STRM output from looping back into Tuliprox. Requesting such an item fails because no stream can be
  opened ("no direct playable source" is logged). This detection needs the media source data, so it only applies
  while `catalog.include_media_sources` is `true`.
* When `catalog.include_media_sources` is `true` and an item reports no media source at all, it is also imported as
  not playable.

An update reads all selected libraries completely before anything is published; an error while reading any of them
fails the input update instead of producing a partial catalog.

#### Updating

The input card in the **Update** tab of the Web UI offers **Update** and **Refresh** for Emby and Jellyfin
inputs. There is no **Force Update** for these inputs. An update contacts the server and reads all selected
libraries; to keep the load low, requests are paged by `catalog.page_size` with `catalog.request_delay_ms` between
pages.

#### Media server playback

Playlist entries of a media server input point to Tuliprox, never to the media server:

* **Direct play proxy:** a play request is answered by streaming the original file from the server through
  Tuliprox (Emby/Jellyfin: `/Videos/{id}/stream?static=true`, with the selected `mediaSourceId`). `Range` requests
  are forwarded, so seeking works and the server's `206` status and `Content-Range` are passed on. Nothing is
  transcoded.
* **Artwork:** posters are fetched from the server on demand (`Primary` image, using the image tag so changes are
  picked up) and served by Tuliprox.
* **No credentials for clients:** the server URL, token, API key and password are never part of playlists, redirects
  or responses. Only `Content-Type`, `Content-Length`, `Content-Range`, `Accept-Ranges`, `ETag` and `Last-Modified`
  are passed from the server to the client.
* **Media source choice (Emby/Jellyfin):** the first local file source is used; a source that supports direct
  play or direct stream is preferred. With `catalog.include_media_sources: false` no source is selected and the
  server's default source is played.

#### Examples

Emby with an API key (server-wide library list, requires an administrator key):

```yaml
inputs:
  - name: emby_main
    type: emby
    url: http://192.0.2.10:8096/emby
    enabled: true
    media_server:
      api_key: "${env:EMBY_API_KEY}"
      libraries:
        - Movies
        - Series
```

Jellyfin with a login, behind a reverse proxy with a path prefix:

```yaml
inputs:
  - name: jellyfin_main
    type: jellyfin
    url: https://media.example.invalid/jellyfin
    username: tuliprox
    password: "${env:JELLYFIN_PASSWORD}"
    enabled: true
    media_server:
      libraries:
        - Movies
        - name: Shows
          kind: tvshows
      catalog:
        page_size: 200
```

The login bootstraps the token and the user id; use a dedicated Jellyfin user that can see the selected libraries.

---

## 3. Routing & Targets (`sources`)

This block links your inputs to one or more output targets and defines how Tuliprox transforms, filters, sorts, and
exports the resulting playlist.
Under `sources:`, you connect `inputs` from the `inputs` section of `source.yml` with one or more `targets`.

```yaml
sources:
  - inputs:
      - my_provider
    targets:
      - name: my_target
        filter:
          processing: 'Group ~ "News"'
          persist: 'EpgId IS NOT EMPTY'
        output:
          - type: m3u
```

### 3.1 `inputs`

`inputs` is a list of input names referencing entries defined in the `inputs` section of `source.yml`.

```yaml
sources:
  - inputs:
      - my_input_a
      - my_input_b
```

> **Note:** The `inputs` list only references previously defined input names. It does not define input behavior itself.

### 3.2 Mixer contract (`mixers`)

`mixers` is a source-local `source.yml` setting. It records named live mixes, their ordered input/stream candidates,
and custom categories without replacing a Target's output configuration. The legacy Target `mixer` setting selects a
Mixer by name and is separate from [Mixer canvas wiring](#mixer-canvas-wiring).
The [Mixer checkout](../operator/mixer-checkout.md) edits a local draft; only **Save** changes saved settings. Testing
one origin or a channel's origins is explicit and does not write the draft.

```yaml
sources:
  - inputs: [provider-a]
    mixers:
      - name: Sports Mix
        live:
          - name: Sports
            candidates:
              - input: provider-a
                stream_id: "100"
        categories:
          - name: Sports
            channels: [Sports]
    targets:
      - name: household
        mixer: Sports Mix
        output:
          - type: xtream
```

`candidates[].input` references an existing configured input name and `stream_id` is the upstream Xtream stream ID.
A target that selects a Mixer with the legacy `mixer` setting processes only playlists from inputs referenced by that
Mixer's live candidates; their source order is retained. It replaces ordinary live groups with one `Mixer` live category:
each configured MIX publishes one named channel from the first available candidate, while retaining that candidate's
input and stream identity for normal Target-owned Xtream delivery. A target without `mixer` continues processing every
input in its Source. Mixer does not create a new output type or a new public Xtream endpoint. Mixer media identity
prioritizes a positive TMDB ID; when absent, VOD falls back to normalized title plus year. Episodes match by TMDB ID or
normalized title, always combined with season and episode numbers so distinct episodes can share an inherited series
TMDB ID without merging. Equivalent VOD and Series candidates collapse to the first source item after identity
matching, so existing Target-owned Xtream publication and playback retain the selected candidate's stream identity.

`MixerHttpProbe::test_candidate` (`backend/core/src/mixer_probe.rs`) composes the bandwidth and metadata reads for one
server-resolved candidate. They start at the same admitted URL and share the bounded redirect transport
(`backend/core/src/mixer_probe/transport.rs`). The caller owns provider admission, cache lifetime and the effective
proxy policy. Both reads request identity encoding and apply their byte limits locally without a seek range. The
separate metadata read feeds the bounded bytes to a pipe-only ffprobe with a media-format allowlist. A positive total
or estimated media bitrate becomes the required bitrate for bandwidth-first QoS classification. A fresh cache hit skips
bandwidth measurement but still reads metadata; a failed metadata read does not invalidate a successful bandwidth sample.
Metadata is not cached and this test does not run automatically.

`MixerHttpProbe::test_candidate_shared` offers the same staged test with an instance-owned `MixerSharedProbeCache`
(`backend/core/src/mixer_probe/shared_cache.rs`). The caller sets a nonzero entry capacity and fixed monotonic TTL.
Ready and pending entries share the LRU bound. A ready sample expires at TTL from publication, and a hit does not extend
its lifetime. A pending attempt expires at TTL from reservation; an expired, superseded, or evicted attempt cannot
publish, even if its HTTP read succeeds. A zero TTL disables caching. Pending attempts do not make other tests wait or
coalesce reads. The local `test_candidate` still uses its caller-supplied clock and TTL.

Before either test, obtain provider admission and resolve the same source for both stages. For the shared path, derive
`MixerProbeKey.profile` from the actual admitted account, resolved source/route, and effective HTTP measurement settings
(including the transport profile); change it when those inputs change. Use an opaque scope identifier, not a raw URL
or credential. The shared cache keys a private digest of input, stream ID, and profile and stores only raw HTTP metrics.
`MixerSharedCandidateTestContext.now_ms` labels the measurement without controlling freshness. On success, `Fresh` means
HTTP was measured by this call and `Cached` means its raw sample was reused; both still run ffprobe separately. A failed
or cancelled HTTP read is not cached. A successful, still-current sample is published before ffprobe, so enrichment
failure or cancellation does not erase it. The authenticated [Mixer candidate test](../rest-api-cookbook.md#test-a-mixer-live-candidate)
uses the shared path after provider admission. It opts into `MixerHttpProbe::with_sample_window`: `timeout` bounds
connection through first payload, then a separate deadline ends the throughput sample. The default core mode without a
window still uses one total deadline and accepts EOF or the byte cap as the end of a sample. Target behavior is unchanged.

The internal Mixer QoS ranker, `rank_mixer_candidates` in `backend/core/src/mixer_qos_ranking.rs`, accepts fresh probe
measurements for one live mix in declared candidate order. Callers pass `None` for missing, expired, or failed results.
It returns original candidate indexes with their QoS classes (Good, Acceptable, then Insufficient), preserving declared
order within each class. Missing measurements and measurements without a positive required bitrate go in a separate
unclassified list, also in declared order. Time to first payload does not affect ranking. Target publication remains
unchanged. Target Xtream playback now opts into measured alternatives only for an ordinary Live `.ts` startup where the
published input/stream identity matches exactly one enabled Mixer definition. Alternatives come from the same Source's
persisted Xtream Live catalog and use the Target's existing VID, output/content authorization, and connection admission.
Only fresh measurements classified Good or Acceptable are attempted, in rank order (configured order breaks ties); an
Insufficient, absent, expired, or bitrate-unknown measurement is not used. Retry is limited to a pre-registration exact
upstream HTTP `503`; transport errors, synthetic/local `503` responses, redirects, direct-source URLs, and existing
sessions do not trigger it. HTTP probe samples become playback measurements only after a successful authenticated probe
and are held in a bounded in-memory cache for up to 60 seconds, scoped to the exact loaded Sources snapshot. The initial
runtime implementation does not dynamically switch a stream after a successful playback begins.

The Mixer status view uses a separate in-memory store of up to 256 observed candidates, scoped to that same snapshot
and the exact `(source_index, input, stream_id)` identity. After catalogue validation, the probe registers an attempt
and stores its typed failure or completed measurement. Responses from superseded attempts cannot replace newer results.
The status store can retain an expired result for display, but never renews the bandwidth sample's monotonic lifetime
on a cache hit. Recording status does not invalidate or extend the player's own fallback measurement.

#### Mixer Target (`targets[].mix`)

> Findable terms: Mixer Target, `mix`, Mixer tile, unified Inputs, Xtream Inputs, previous Mixer format.

A **Mixer Target** is a Target that unifies several Xtream or Xtream Batch Inputs and publishes through its own
Outputs. The flow is **Inputs → Mixer Target → Outputs**; no block sits between the Inputs and the Target.

```yaml
sources:
  - inputs: [server-a, server-b]
    targets:
      - name: Sports Mix
        mix:
          live:
            - name: Sports
              candidates:
                - input: server-a
                  stream_id: "100"
                - input: server-b
                  stream_id: "200"
          categories:
            - name: Sports
              channels: [Sports]
        output:
          - type: xtream
```

* **`mix` present**, even as `mix: {}`, makes the Target a Mixer Target. Without `mix` the Target is ordinary and its
  saved configuration is unchanged. The Target keeps its own `name`, `enabled` and `output`. It needs at least one
  Output and cannot also set the legacy `mixer` selection.
* **Inputs:** every Input of the Target's Source feeds it, in the configured order. A Source with a Mixer Target may
  list only Xtream and Xtream Batch Inputs (`Mixer Target '<name>' accepts only Xtream inputs, but '<input>' is not
  one`). The Target can be saved before any Input is connected. A Mixer saved by the previous format never feeds a
  Mixer Target, even if its `targets` still names it.
* **Live:** each channel under `mix.live` publishes one row under its configured name in the Target's `Mixer` Live
  category. The selected row comes from the first configured candidate that the Target processed. The name and group
  are set on the projected copy; its Input and stream ID remain unchanged. An ordinary Target sharing that Input still
  reads its own groups, channels and virtual IDs. An Update that selects only the Mixer does not publish to that
  ordinary Target. A channel with no available candidate is skipped. With no configured channels, the Live groups pass
  through unchanged. Saving Sources alone does not replace the last published playlist.
* **Movies and Series:** equivalent items are collapsed to the first Input's item, as for the legacy binding.
* **Source Editor:** the **Mixer** tile under Targets adds a Mixer Target. Only the Xtream input tile connects to it,
  and it connects to Output blocks like any Target. Double-click it to open the
  [Mixer checkout](../operator/mixer-checkout.md). **Target options** in the checkout header opens the ordinary Target
  form for its name, filter, sort and mapping.
* **Previous format:** `sources[].mixers` with `input_refs` and `targets` is still read and is preserved by saves that
  do not touch it. Its blocks stay between Inputs and Targets, cannot be edited or duplicated, and keep delivering as
  described in [Mixer canvas wiring](#mixer-canvas-wiring). They are not converted: recreate the Mixer as a Mixer
  Target and remove the old definition from `source.yml`.

Validation lives in `ConfigTargetDto::prepare` and `SourcesConfigDto::prepare`. The runtime keeps each Mixer Target's
mix in `SourcesConfig::target_mixes` and reads it through `SourcesConfig::mixer_target`.

#### Saving Mixer Sources in the Web UI Source Editor

The Source Editor keeps a Mixer-bearing Source together when you edit its Targets or outputs. It preserves the ordered
input list, all Mixer definitions (including unbound ones), and the remaining Targets' Mixer bindings. A Source that
already had no Targets stays in its original order. A separate Source with the same inputs stays separate. Sources
without Mixers still save as one Source per Target. [Mixer checkout](../operator/mixer-checkout.md) can use Live catalogs
from different Sources, including eligible Inputs of saved candidates when `input_refs` is empty. The location of
its definition in `source.yml` is internal; no Input owns a Mixer. Confirmation saves the current canvas, including the
Mixer definition and its wires, without rewriting unchanged Mixer input references or legacy Mixer output fields.

Save is blocked if you change a protected Target's input connections, rename or replace any of the Source's original
input blocks, or duplicate a legacy Mixer-bound Target. Reusing the original input name on a new block does not restore
its connection. If no original Target remains on a protected Source, save retains the original Targets rather than
reassigning them to another Source. Use `source.yml` for deliberate changes to legacy Target bindings.

A graph reload or block deletion closes open edit forms; reopen the form on the current block. In Setup, the Sources
step waits for the server draft before enabling editing or Next. A delivered empty draft is valid for a fresh install.
An invalid edit blocks forward navigation until corrected or until you leave the Sources step and discard the invalid edit.

#### Mixer canvas wiring

> Findable terms: Mixer block, Mixer wire, canvas, `input_refs`, `targets`, `outputs`, Source Editor, Xtream input tile.

This is the **previous** Mixer format. New Mixers are [Mixer Targets](#mixer-target-targetsmix); the editor no longer
creates these blocks, but it still loads and saves the ones a file already has.

The canvas flow is **Input → optional Mixer → Target → Outputs**. An Input can feed a Target directly. Adding a Mixer
feed does not change existing Input → Target → Output connections, Target settings, or the legacy Target `mixer`
selection described above.

* **Mixer input port:** accepts only the Xtream input tile, which covers Xtream and Xtream Batch. Jellyfin and Emby
  inputs, Targets, Outputs, and other Mixers cannot feed a Mixer.
* **Mixer output port:** connects only to Targets. One Mixer may feed several Targets.
* **Output blocks:** Xtream, M3U, HDHomeRun, STRM, and Plugin Outputs are terminal. Each has a single upstream Target;
  a Mixer cannot connect directly to an Output.

Saving the canvas writes the wires into the Mixer's own definition and nowhere else:

* `input_refs` stores Input → Mixer wires as one `source_key` and `input_name` pair per connected Input. When the wires
  change, the editor saves them in connection order, not sorted by Source key or Input name. Reloading restores the
  saved order; saving without changing the incoming wires does not reorder them.
* `targets` stores Mixer → Target wires by Target `name`. Names can refer to Targets in any Source, and more than one
  Mixer can reference the same Target. Configuration validation trims surrounding whitespace and rejects an unknown
  name with `Mixer '<mixer>' references unknown Target '<target>'`. When editing the YAML by hand, update or remove
  the reference in the same edit that renames or deletes the Target. Validation lives in `SourcesConfigDto::prepare`
  in `shared/src/model/config/source.rs`.

Deleting a Target from the **Playlists** table also removes wires to that Target from every Mixer, including Mixers
in other Sources. It does not remove the Mixers or change their other wires.

Deleting a saved Mixer block in the Source Editor makes the next canvas save fail with an error naming the Mixer.
Reload **Sources** to restore the block from the saved configuration; reloading discards unsaved canvas edits.
Discarding a new, unsaved Mixer block does not block save. To remove a Mixer permanently, edit `source.yml` and
check for any legacy `targets[].mixer` references to it. The editor does not change those references automatically.

Empty fields are omitted. When `input_refs` is absent or empty, the editor uses the owning Source's input list as
legacy wiring. It only draws a wire for a registered Xtream or Xtream Batch Input. When `targets` is absent or empty,
the Mixer has no outgoing wires. The editor does not create a default Output for a Mixer.

Existing files may contain the obsolete experimental `mixers[].outputs` field. It is preserved for compatibility but
does not create canvas blocks, publish anything, or move its entries into a Target. Configure Outputs in `targets[].output`.

A Mixer input that was not rewired keeps its saved `input_refs` exactly, so an Input name shared by several Sources is
never resolved again. A rewired input is resolved by Input name: the save is blocked when that name is listed by more
than one Source or by none (`Cannot save Mixer wire for Input '<name>': its Source ownership is ambiguous.`).

A Mixer → Target wire delivers the Mixer feed described in [Mixer feed delivery](#mixer-feed-delivery).

When Sources loads or you run auto-layout, Mixer blocks are stacked between the Input and Target columns without
changing the layout of Inputs, Targets, or Outputs. The layout aligns Mixers to the topmost Targets they feed where
space permits, without overlapping other Mixers.

Double-click a Mixer block with connected Xtream Inputs to open [checkout](../operator/mixer-checkout.md), even with
unsaved canvas changes. **Save** in Confirmation writes the Mixer definition, its wires, and the other pending edits as
one Sources change. The canvas Save directs you to checkout if a new Mixer has not been reviewed.

Duplicating a Mixer block creates an independent, unnamed draft, so the saved Mixer keeps its wires. The copy is wired
only to the copies of the selected neighbours. Connect and confirm it in checkout, or discard the copy before saving.

#### Mixer feed delivery

> Findable terms: Mixer feed, wired Mixer, `mixer.targets`, `Mixer` category, persisted playlist, playlist update.

An enabled Mixer that lists a Target in `targets` delivers its content to that Target during a playlist update. The
Target keeps its own inputs and runs the delivery through its ordinary filter, mapping and rename pipeline.

* **Trigger:** the Mixer is enabled and the Target is updated. A disabled Mixer delivers nothing.
* **Inputs:** the Mixer's wired Inputs (`input_refs`), or the Inputs of its live candidates when it has no saved wires.
  When `input_refs` is set, live candidates from unlisted Inputs are skipped, even if a direct connection or another
  Mixer makes those Inputs available to the same Target. The remaining candidates keep their configured order.
* **Loading:** when a Source is updated, each such Input that the Source does not already list is read from its
  persisted playlist under the Input's update lock. No provider is contacted and no download starts. An unreadable
  playlist contributes nothing and logs a warning during a normal update.
* **Replace Target Contents:** if a Target uses a Mixer feed from outside its Source and an enabled feed Input has no
  usable saved playlist (missing, unreadable, or empty), that Target's replacement fails and its published playlist
  stays in place. The error names the unavailable Input. Unrelated Targets can still be replaced.
* **Live projection:** before Target processing, the Mixer selects the first available feed candidate per configured
  channel and assigns the configured name and the `Mixer` category, keeping the Input and stream identity. The Target's
  regular filters, mapping, and rename rules then act on those rows. When there are no configured live channels, the
  feed's live groups pass through without projection.
* **Movie cards:** after Target processing, equivalent feed movies from one Mixer with explicit `input_refs` keep the
  row from the first Input in the saved wire order that still has the movie. Download and cache loading order do not
  decide this priority. If a movie's rows span more than one Mixer, a contributing Input is shared by Mixers, or the
  order is implicit, the previous first-processed-row rule still applies. Direct Target rows are not part of the
  collapse.
* **Xtream movie visibility:** listing, details, and playback recognize already published movie rows from enabled
  Xtream or Xtream Batch Inputs that feed the Target through an enabled Mixer, in addition to its direct Inputs.
  The usual `skip_vod`, disabled Input or alias, user permissions, and content rules still apply. If the direct
  Inputs all skip VOD, an active Mixer can still supply movies. Removing the wire or disabling the Mixer hides its
  retained movie rows once the new configuration is active, unless another eligible path still supplies that Input.
  When other suppliers remain, unfiltered users may still see the emptied categories until the next refresh.
  The retained playlist and Target IDs do not change. A legacy `target.mixer` selection does not add canvas
  suppliers to its VOD scope.
* **Series cards and episodes:** already resolved series with the same positive series TMDB ID can be joined when
  their rows come from a single Mixer with explicit `input_refs`. The first Input in that order supplies the series
  card, even if the Target keeps the card but filters out all of that Input's episodes and another Input still
  contributes confirmed episodes. Each episode is linked to its original series before matching by season and episode
  number. Overlapping positions must agree on title, TMDB ID (if present), release date, duration, and the available
  audio and video metadata. An unresolved or conflicting group keeps its previous behavior; there is no review queue
  yet. The Xtream series card lists the selected episodes that survive its output filter, using their Target virtual
  IDs rather than the providers' numeric IDs. This does not retain playback alternatives or add VOD QoS.
* **Scope:** Targets of the same Source that the Mixer does not wire receive none of the feed. An Input already connected
  directly is not loaded again or copied into the `Mixer` category: the Target keeps its direct rows and their existing
  identities. Several Mixers wired to one Target contribute Live rows to the same initial `Mixer` category.
* **Legacy:** a Target with the legacy `mixer` selection keeps that exclusive behavior and receives no canvas feed.

Not delivered yet: an Input whose own Source has no Target is never downloaded by an update, so its feed uses the last
persisted playlist. A feed carries no Input EPG guide.

Source map: `mixer_feed_input_names`, `wired_mixer_feed_for_target`, `project_wired_mixer_live`, and
`merge_wired_mixer_media` in `backend/processing/src/processor/playlist/target.rs`; feed loading in `process_source`
in `backend/processing/src/processor/playlist/ingest/jobs.rs`. Series reconciliation lives in
`backend/processing/src/processor/playlist/mixer_series.rs`; `resolve_mixer_series_episode_ids` in
`backend/repository/src/playlist_repository/episode.rs` resolves the visible episode IDs for each Xtream publication.
`AppConfig::vod_catalogue_sources` in `backend/core/src/model/config/app.rs` resolves current VOD suppliers for
Xtream listings and playback; cluster skip checks use that same supplier set only for VOD.

### 3.3 `targets`

A `target` defines the final transformed playlist that clients consume.
Tuliprox supports multiple targets per source, and each target can export to multiple output formats simultaneously.

```yaml
sources:
  - inputs:
      - my_provider
    targets:
      - name: my_target
        enabled: true
        processing_order: frm
        filter: 'Group ~ ".*"'
        rename: [ ]
        mapping: [ ]
        sort: { }
        options:
          ignore_logo: false
          epg_output:
            clear_invalid_ids: false
            adopt_guide_id_case: true
            lowercase_ids: false
            lowercase_xmltv_display_names: false
          share_live_streams:
            hls: false
            mpeg_ts: false
          remove_duplicates: false
        output:
          - type: xtream
        favourites: [ ]
        watch: [ ]
        use_memory_cache: false

  targets:
    - name: my_target
      processing_order: rmf
      filter: 'Group ~ "Sports.*"'
      rename:
        - field: group
          pattern: '^UK '
          new_name: ''
      mapping:
        - sports_map
      output:
        - type: m3u
```

#### Target Parameters

| Parameter          | Type          | Required | Default   | Technical Impact & Background                                                                                                                                                                                                |
| :----------------- | :------------ | :------: | :-------- | :--------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `enabled`          | Bool          | No       | `true`    | If set to `false`, Tuliprox skips building this target during normal processing. This reduces CPU, disk, and upstream workload, but the target can still be selected explicitly via CLI target execution if matched by `-t`. |
| `name`             | String        | No       | `default` | Logical target name. If not `default`, it must be unique. Unique names are important for selective execution (`-t <target_name>`) and for clearly separating output identities in Tuliprox's processing pipeline.            |
| mixer              | String        | No       |           | Optional source-local Mixer; preserves target output configuration.                                                                                                                                                          |
| `processing_order` | Enum          | No       | `frm`     | Defines execution order for **F**ilter, **R**ename, and **M**ap. This directly changes which intermediate state downstream steps operate on and can therefore materially alter the final playlist result.                    |
| `filter`           | String or Map | No       |           | Optional target filter. A string is the backward-compatible `processing` filter. A map can define optional `processing` and `persist` stages.                                                                                |
| `rename`           | List          | No       |           | Regex-based transformations applied to selected fields. This is commonly used to normalize channel/group labels before sorting, mapping, or export.                                                                          |
| `mapping`          | List          | No       |           | References mapping IDs from `mapping.yml` for advanced transformation logic. This is where deep structural rewriting and metadata normalization can be applied.                                                              |
| `sort`             | Object        | No       |           | Defines ordering for groups and channels after transformations. This affects the final playlist structure seen by clients and can significantly improve navigation quality in IPTV players.                                  |
| `options`          | Object        | No       |           | Target-level behavior switches such as logo suppression, duplicate removal, and shared live-stream handling. These options influence memory usage, playlist cleanliness, and reverse-proxy behavior.                         |
| `output`           | List          | Yes      |           | Mandatory list of output formats. A single target can generate multiple output representations (e.g., `xtream`, `m3u`, `strm`, `hdhomerun`) from the same transformed result set.                                            |
| `curation`         | Object        | No       |           | Optional target-wide catalog policy with Trakt and/or TMDB Trending sources. Mutually exclusive with legacy `output[].trakt`; see [target-wide curation](#target-wide-curation-curation).                                    |
| `favourites`       | List          | No       |           | Duplicates final transformed channels into dedicated favorite groups after processing is complete. This adds curated views without changing the original group structure.                                                    |
| `watch`            | List          | No       |           | Watch entries for this target: channel changes in matching groups and/or matching groups that appear or disappear. Changes are reported as Messaging events; see [Watch](#329-watch-watch).                                  |
| `use_memory_cache` | Bool          | No       | `false`   | If enabled, the final playlist is cached in RAM to speed up M3U downloads and Xtream lists (in sorted-index order). Series season and episode details remain on disk to keep RAM usage lean.                                 |

---

### 3.2.1 `processing_order`

The processing order defines how Tuliprox applies:

* **F**ilter
* **R**ename
* **M**ap

Valid values are:

* `frm` (default)
* `fmr`
* `rfm`
* `rmf`
* `mfr`
* `mrf`

> **Note:** The selected processing order can change the final result significantly.
> For example, if renaming occurs before filtering, the filter must match the renamed state rather than the original
> source value.

`processing_order` only arranges the `processing`-stage mapping blocks around filter and rename. Mapping blocks that
opt into `stage: after_epg` always run once EPG enrichment has completed, regardless of `processing_order`.

---

### 3.2.2 `filter`

The target-level `filter` uses Tuliprox's filter DSL and is optional. The scalar form remains backward compatible and
runs at the `F` position of `processing_order`:

```yaml
filter: 'Group ~ "Sports.*"'
```

To filter the final transformed state, use the staged form. Both fields are optional, but at least one must be present:

```yaml
filter:
  processing: 'Type = live'
  persist: 'EpgId IS NOT EMPTY'
```

`processing` runs at the normal `F` position. The target then applies favourites, merges groups, performs post-merge
content deduplication, evaluates any configured curation selectors (Trakt and/or TMDB), and derives the base and Xtream appearance views.
`persist` runs after each view is sorted, numbered, and counted, immediately before output filters, watch evaluation, and
persistence. Output-level filters remain plain strings and have no configurable stage.

You can define complex strings or regex patterns exactly once in [template.yml](./template.md)
and call them by wrapping the template name in exclamation marks: `!MACRO_NAME!`.
For less verbose expression definitions, inline filter definitions are also supported.

Tuliprox supports the following filter expression types:

* Use `NOT` for exclusion logic
* Use `AND` / `OR` for boolean combinations
* Type Comparison: `Type = vod` or `Type = live` or `Type = series`
* Regular expression comparison: `([fieldname]) ~ "regexp"` <br>
  The `[fieldname]` can be `Group`, `Title`, `Name`, `Caption`, `Url`, `Genre`, `Input`, `EpgId` or `Type`.
* String comparison (case-insensitive, no regex needed):
  * Equal (`=`): `Group = "Sports"` matches the complete text `Sports`.
  * Not equal (`!=`): `Group != "Sports"` matches every other group name.
  * Substring: `Title CONTAINS "HD"`
  * Prefix: `Caption STARTSWITH "DE:"`
  * Case-insensitivity is ASCII-only: ASCII letters match regardless of case, non-ASCII characters must match
    exactly. `Title CONTAINS "cinéma"` matches `Cinéma` but not `CINÉMA`.
* Presence comparison: `EpgId IS EMPTY` matches a missing or empty field; `EpgId IS NOT EMPTY` matches a populated field.
  This is especially useful in a `persist` filter after `epg_output.clear_invalid_ids` has removed unresolved EPG IDs.
  `EpgId = EMPTY` and `EpgId != EMPTY` are accepted as aliases and normalize to the `IS` forms.
* Set membership (case-insensitive exact match against a list): `Group IN ["Sports", "News"]`
* Numeric comparison on the channel number: `Chno = 5`, `Chno != 5`, `Chno > 100`, `Chno >= 100`, `Chno < 200`, `Chno <= 200`
* Numeric comparison on the detected quality tier: `Quality >= 3` <br>
  The tier is derived from quality tokens in the caption: `5` = 4K/UHD/2160p, `4` = QHD/1440p, `3` = FHD/1080p,
  `2` = HD/720p, `1` = SD/480p/576p, `0` = no recognized quality token.
* Numeric comparison on the release year: `Year >= 2020`, `Year = 2024`, `Year < 2000` <br>
  `Year` is the release year (`1870` to `2100`): for movies the year the input states (Xtream `year`, media server or
  NFO `year`) when present, otherwise the year of the stream's release date (VOD details, series, or episodes). Live
  channels and items without a known year never match a numeric comparison, so select them with `Year IS EMPTY`;
  `Year IS NOT EMPTY` matches items with a known year.
* Numeric comparison on the IMDb rating: `Rating = 8`, `Rating != 8`, `Rating > 6`, `Rating >= 6.5`, `Rating < 5`,
  `Rating <= 5.5` <br>
  `Rating` is the effective rating from `0` to `10` with one fraction digit. An unrated item never matches a numeric
  comparison, so select it with `Rating IS EMPTY`. `Rating IS NOT EMPTY` matches rated items.
* Numeric comparison on the IMDb vote count: `Votes >= 5000`, `Votes < 100` <br>
  `Votes` is the raw IMDb vote count. An item without a known vote count never matches a numeric comparison, so
  select it with `Votes IS EMPTY`; `Votes IS NOT EMPTY` matches items with a known count.
  Series use the series rating, not episode ratings.
  `Votes` requires [`metadata_update.imdb`](metadata-update.md#5-imdb-ratings-imdb); `Rating` works without it (it is
  then the provider rating) and needs `metadata_update.imdb` only for IMDb-based ratings (`rating_source` `imdb` or
  `imdb_then_provider`).
  Examples: `Rating > 6`, `Rating >= 6.5 AND Votes >= 5000`, `Type = movie AND (Rating >= 7 OR Rating IS EMPTY)`.
* Filters don't have operator precedence, so please use parentheses
* You can apply Morgan’s Law `NOT (A) AND NOT (B)`is the same as `NOT( A OR B)`
* A filter is limited to about 10000 terms in total, counted over the whole expression including nested groups. Larger
  filters are rejected with an error naming the limit.
* Parentheses may nest up to 256 levels. Deeper nesting is rejected before the filter is parsed.
* A filter text is limited to 8 MB after templates are applied. Longer text is rejected before it is parsed.

> **Note:**
>
> * If you use special characters like `+ | [ ] ( )` inside the filter expression you must escape them correctly with
    backslashes.
> * When testing expressions externally, e.g. [regex101.com](https://regex101.com/), select the **Rust** flavor.
    > This helps avoid mismatches between development-time testing and Tuliprox runtime behavior.
>
> > **⚠️ Warning:** Filter expressions are evaluated using Rust-style regex behavior.
> Unsupported features such as lookarounds and backreferences are not available, so patterns copied from PCRE-based
> > tools may need adjustment.

#### Example Filter

```yaml
targets:
  - name: regional_mix
    filter: '((Group ~ "^DE.*") AND (NOT Title ~ ".*Shopping.*")) OR (Group ~ "^AU.*")'
    output:
      - type: m3u
```

This example keeps:

* entries from groups starting with `DE`, except titles containing `Shopping`
* all entries from groups starting with `AU`

#### Understanding filters without technical background

Think of a filter as a set of questions that Tuliprox asks about every channel. `Group = "Sports"` asks whether the
complete group name is `Sports`, while `Group != "Sports"` asks whether it is anything else. `CONTAINS` searches for a
piece of text, `STARTSWITH` checks the beginning, and `IS EMPTY` checks whether a value is missing. Join questions with
`AND` when all of them must be true, with `OR` when one is enough, and put `NOT` before a question to reverse it.
Parentheses make clear which questions belong together. Text values always use quotes: `Group = "EMPTY"` searches for
the literal group name `EMPTY`, whereas `EpgId = EMPTY` without quotes is the short form of `EpgId IS EMPTY` and checks
for a missing EPG ID. In practice, start with one simple question and add further conditions only when needed.

#### Target bouquet filter in the Web UI

The Source Editor provides an additional **Bouquets** row below a target's regular filter settings. The row shows
whether the target currently has no bouquet filter or summarizes the active mode and group count. Its action button
opens the bouquet editor as a full-size stacked view; use the back button to return to the unchanged target form.
The target shown in the title is informational because the editor always belongs to the target from which it was
opened.

The bouquet is an additional, target-specific group filter and supports two modes:

* **Whitelist** keeps only the selected groups.
* **Blacklist** removes the selected groups and keeps the others.

Live, VOD, and Series selections are independent. One cluster may intentionally have an empty selection while groups
remain selected in another cluster. If no group is selected in any cluster, the bouquet is unrestricted and the target
keeps all groups; a completely empty selection never means "publish an empty playlist". Saving or resetting the
bouquet takes effect during the next playlist update.

The available groups are read from the raw catalogs produced by playlist processing. A new installation or deleted
raw catalog therefore shows no available groups until a playlist update has completed. Missing catalogs and a missing
saved bouquet are normal states, not configuration errors.

Bouquet files are associated with the unique target name rather than the transient numeric target ID used by the Web
UI. Renaming a target through the Source Editor removes the bouquet stored under the old name; no bouquet is created or
moved under the new target name. Deleting a target removes its bouquet together with the target.

> **Update safety:** Tuliprox treats a completely empty input or target playlist as a failed refresh and retains the
> previously published data. This protects stable virtual IDs when a provider temporarily returns no data or a download
> fails. Consequently, an intentionally empty playlist is not persisted through a normal update.

---

### 3.2.3 `rename`

The `rename` block is a list of rename rules applied to selected fields.
Each rule performs regex-based search and replace using capture groups where needed.

#### Rename Parameters

| Parameter  | Type           | Required | Default | Technical Impact & Background                                                                                                                                                                    |
| :--------- | :------------- | :------: | :------ | :----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `field`    | Enum           | Yes      |         | Field to transform, can be `group`, `title`, `name`, `caption` or `url`. This determines which part of the playlist entry Tuliprox rewrites before later stages such as sorting or final export. |
| `pattern`  | String (Regex) | Yes      |         | Regular expression used to match the current value of the selected field. This enables structural normalization of inconsistent source naming schemes.                                           |
| `new_name` | String         | Yes      |         | Replacement string. It can reference regex capture groups via `$1`, `$2`, and so on. This allows Tuliprox to preserve selected original content while reformatting labels.                       |

#### Rename Example

Example:

```yaml
rename:
  - field: group
    pattern: '^DE(.*)'
    new_name: '1. DE$1'
```

In above example, every group beginning with `DE` is renamed to start with `1.`, for example:

* `DE Sports` → `1. DE Sports`
* `DE Movies` → `1. DE Movies`

This can be useful for players that ignore provider order and perform their own alphabetical sorting.

> **Note:** The effective value that `rename` sees depends on `processing_order`.
> If mapping runs before renaming, your rename pattern must match the already mapped value rather than the original
> source value.

---

### 3.2.4 `mapping`

The `mapping` block references a list of mapping identifiers (IDs) defined in your [mapping files](./mapping-dsl.md) (
default: `mapping.yml`).

```yaml
mapping:
  - map_cleanup
  - map_regional_groups
  - map_vod_enrichment
```

#### Mapping Parameters

| Parameter | Type            | Required | Default | Technical Impact & Background                                                                                                                                                                                                             |
| :-------- | :-------------- | :------: | :------ | :---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `mapping` | List of Strings | No       |         | Ordered list of mapping IDs to apply. Each referenced mapping can perform deep transformations on the playlist structure, metadata, grouping, or labels, making this one of the most powerful target-level processing stages in Tuliprox. |

To define a new mapping IDs see details in chapter [Mapper DSL & Logic](./mapping-dsl.md).

---

### 3.2.5 `sort`

The `sort` block defines ordering rules for groups and channels.

It has the following top-level attributes:

* `match_as_ascii` *optional*, default `false`
* `rules`

#### Sort Parameters

| Parameter        | Type | Required | Default | Technical Impact & Background                                                                                                                                                                            |
| :--------------- | :--- | :------: | :------ | :------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `match_as_ascii` | Bool | No       | `false` | If enabled, Tuliprox normalizes accented characters during sorting comparisons. This improves deterministic ordering across multilingual playlists without modifying the original visible channel names. |
| `rules`          | List | Yes      |         | Ordered list of sort rules. Each rule is evaluated against the playlist after transformation, and directly shapes the browsing order clients see in the final target.                                    |

#### `rules`

Each sort rule supports the following entries:

| Parameter  | Type   | Required | Default | Technical Impact & Background                                                                                                                                                                                               |
| :--------- | :----- | :------: | :------ | :-------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `target`   | Enum   | Yes      |         | Defines whether the rule sorts `group` or `channel` entries. This changes whether Tuliprox reorders category containers or items within those categories.                                                                   |
| `field`    | String | Yes      |         | Sort field. For `channel`: `title`, `name`, `caption`, `url`, or `quality` (detected quality tier, best used with `order: desc`). For `group`: `group`. This determines which final-state value Tuliprox uses for ordering. |
| `filter`   | String | Yes      |         | Filter expression defining which entries the rule applies to. This makes it possible to sort only selected subsets of the playlist instead of the entire target uniformly.                                                  |
| `order`    | Enum   | Yes      |         | `asc`, `desc`, or `none`. `none` preserves source order for matched entries and is useful when provider order should remain untouched.                                                                                      |
| `natural`  | Bool   | No       | `false` | Natural sort: numbers embedded in values compare numerically instead of lexicographically, so `Channel 2` sorts before `Channel 10`. Applies to the rule's value and sequence capture comparisons.                          |
| `sequence` | List   | No       |         | Ordered regex list used for index-based sorting. When present, Tuliprox prioritizes regex sequence position over `order`, enabling explicit semantic ordering such as quality tiers or curated group precedence.            |

> **Note:** Sort rules must be written with the configured `processing_order` in mind,
> because sorting operates on the transformed state that exists at that point in the pipeline.
>
> **Multi-field sorting:** rules are applied in the order they are declared. When a rule compares
> equal, the next rule decides — so a `channel` rule on `group` followed by one on `caption`
> produces group-then-caption ordering.

The Playlist Explorer can write a group order rule for you (`sequence` of anchored group names with
`filter: Type = live|vod|series`); see [Group order](playlist-overrides.md#125-group-order).

#### Sort Example

```yaml
sort:
  match_as_ascii: false
  rules:
    - target: group
      order: asc
      filter: 'Group ~ ".*"'
      field: group
      sequence:
        - '^Freetv'
        - '^Shopping'
        - '^Entertainment'
        - '^Sunrise'
    - target: channel
      order: asc
      filter: 'Group ~ ".*"'
      field: title
      sequence:
        - '(?P<c1>.*?)\bUHD\b'
        - '(?P<c1>.*?)\bFHD\b'
        - '(?P<c1>.*?)\bHD\b'
        - '(?P<c1>.*?)\bSD\b'
```

**Named Capture Groups** in `sequence`

To sort by specific parts of a value, use named capture groups such as:

1. `c1`
2. `c2`
3. `c3`

> **Note:**
>
> * The numeric suffix defines priority. c1 > c2 > c3

This allows Tuliprox to perform structured multi-level sorting based on extracted fragments of a channel title or label.

In the example above:

* groups are ordered according to the explicit `sequence`
* Channels within the `Freetv` group are first sorted by `quality` (as matched by the regexp sequence), and then by the
  `captured prefix`.

---

### 3.2.6 `options`

Target-level `options` control behavior of the final playlist independent of output type.

```yaml
targets:
  - name: xc_m3u
    output:
      - type: xtream
        skip_live_direct_source: true
        skip_video_direct_source: true
      - type: m3u
      - type: strm
        directory: /tmp/kodi
      - type: hdhomerun
        username: hdhruser
        device: hdhr1
        use_output: xtream
    options:
      ignore_logo: false
      epg_output:
        clear_invalid_ids: false
        adopt_guide_id_case: true
        lowercase_ids: true
        lowercase_xmltv_display_names: false
      share_live_streams:
        hls: true
        mpeg_ts: true
      remove_duplicates: false
      deduplicate:
        match_by: caption
        keep: best_quality
        match_as_ascii: false
      failover_groups:
        enabled: true
```

#### Target Option Parameters

| Parameter                                  | Type | Required | Default | Technical Impact & Background                                                                                                                                                                                                                                                                                                                                                                    |
| :----------------------------------------- | :--- | :------: | :------ | :----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `ignore_logo`                              | Bool | No       | `false` | Ignores `tvg-logo` and `tvg-logo-small` attributes. This reduces downstream device-side logo caching and can keep generated M3U playlists leaner for clients with limited storage or poor cache invalidation behavior.                                                                                                                                                                           |
| `share_live_streams.hls`                   | Bool | No       | `false` | Enables HLS live sharing for the new HLS cache proxy path. This is a configuration switch for the HLS cache feature and is independent from MPEG-TS stream sharing.                                                                                                                                                                                                                              |
| `share_live_streams.mpeg_ts`               | Bool | No       | `false` | Allows Tuliprox to share MPEG-TS live stream connections in reverse proxy mode. This can reduce upstream provider connection usage when multiple clients watch the same channel, but it increases memory usage per shared channel.                                                                                                                                                               |
| `remove_duplicates`                        | Bool | No       | `false` | Legacy pre-transform identity deduplication. It runs independently for each input before the F/R/M pipe and removes repeated source identities before mapping can emit additional items. The field remains supported for backward compatibility.                                                                                                                                                 |
| `deduplicate`                              | Map  | No       | -       | Post-merge, quality-aware content deduplication. See [Quality-Aware Deduplication](#quality-aware-deduplication-example).                                                                                                                                                                                                                                                                        |
| `epg_output.clear_invalid_ids`             | Bool | No       | `false` | Clears an EPG ID when it does not resolve to the processed EPG data. Playlist entries are never removed. Smart matching runs first, and IDs introduced or changed by later mappings are validated again before the `persist` filter.                                                                                                                                                             |
| `epg_output.adopt_guide_id_case`           | Bool | No       | `true`  | Rewrites a live channel EPG id that matches a guide channel only case-insensitively (for example `usa4k.us` against `<channel id="USA4K.us">`) to the guide's exact spelling, so the M3U `tvg-id`, Xtream `epg_channel_id`, XMLTV `<channel id>` and EPG API lookups use the same id. Set `false` to keep the playlist's original spelling. Changing this option requires a full target refresh. |
| `epg_output.lowercase_ids`                 | Bool | No       | `false` | Canonicalizes visible technical EPG IDs with ASCII lowercase across M3U `tvg-id`, Xtream `epg_channel_id`, XMLTV channel/programme references, and EPG API responses. Changing this option requires a full target refresh.                                                                                                                                                                       |
| `epg_output.lowercase_xmltv_display_names` | Bool | No       | `false` | Applies Unicode lowercase exclusively to XMLTV `<display-name>` values during serialization. Playlist names, Xtream names, programme titles, and programme descriptions remain unchanged; persisted target data does not require rebuilding.                                                                                                                                                     |
| `failover_groups`                          | Map  | No       | -       | Turns failover groups on for this target (`enabled`) and overrides single global settings of `config.yml` `failover_groups`. See [Failover Groups & Stream Failover](./failover-groups.md).                                                                                                                                                                                                      |
| `force_redirect`                           | Bool | No       | `false` | Optional redirect-related behavior switch. This influences how Tuliprox serves final stream delivery where redirect-style output handling is required by the deployment model.                                                                                                                                                                                                                   |

> **Shared HLS:** `share_live_streams.hls` requires `reverse_proxy.hls_cache` in `config.yml`.
> Start with [Shared HLS Sessions](./shared-hls-sessions.md) for the feature overview and
> [Shared HLS Configuration](./shared-hls-configuration.md) for the full setup checklist.
>
> Use the object form shown above. The old boolean style `share_live_streams: true` is not valid for this configuration,
> because HLS sharing and MPEG-TS sharing are independent switches.
>
> **⚠️ Warning:** When `share_live_streams.mpeg_ts` is enabled, each shared channel consumes at least **12 MB** of memory,
> regardless of the number of connected clients.
> If the reverse-proxy buffer size is increased above `1024`, memory usage increases accordingly.
> Example: with a buffer size of `2048`, each shared channel consumes at least **24 MB**.

#### Quality-Aware Deduplication Example

`deduplicate` runs after all inputs have been transformed and merged, so mappings affect the comparison. Channels
whose match value is identical after stripping quality tokens (`4K`, `UHD`, `2160p`, `QHD`, `1440p`, `FHD`, `1080p`,
`HD`, `720p`, `SD`, `480p`, `576p`) collapse to one entry. Sub-keys:

* `match_by`: `caption` (default), `name`, `title`, `tmdb` or `tmdb_then_caption`.
  * `caption`, `name` and `title` match per cluster across all groups.
  * `tmdb` matches movies and series by TMDB id, only within the same group. Live channels, episodes and items
    without a TMDB id are ignored (episodes carry the TMDB id of their series, so they are never matched by it).
  * `tmdb_then_caption` uses the TMDB id when the item has one and the caption otherwise, also only within the same
    group. Two films with the same title but different TMDB ids (remakes) stay separate. Episodes are never
    deduplicated in this mode either, because two episodes with the same title can belong to different series.
* `keep`: `best_quality` (default, ranked from the caption), `first`, or `plugin:<id>`.
* `match_as_ascii`: default `false`.

Ties keep the first occurrence. TMDB ids come from the provider or from the background metadata resolution, so an
id found by the resolution is used from the next update on.

Keep only the best-quality copy of every channel, collapsing entries like `News HD`, `News FHD`, and `NEWS [4K]`
into the single `NEWS [4K]` entry:

```yaml
targets:
  - name: clean_target
    filter: 'Group ~ ".*"'
    options:
      deduplicate:
        match_by: caption      # caption (default) | name | title | tmdb | tmdb_then_caption
        keep: best_quality     # best_quality (default) | first
        match_as_ascii: false  # true: "Café HD" matches "Cafe FHD"
    output:
      - type: m3u
```

* Matching compares the selected field with quality tokens stripped and remaining words lowercased,
  so unrelated channels never collapse.
* `keep: first` keeps the first occurrence in playlist order instead of the highest quality tier
  (useful when provider ordering already encodes your preference).
* Deduplication runs after group merging and before sorting; groups left empty are removed.

#### EPG Output Normalization

`epg_output` applies to the entire target so every output format uses the same EPG identity space. The two
lowercase options default to `false`. `adopt_guide_id_case` defaults to `true`, so even when every option is omitted,
a live channel id that matches a guide channel only case-insensitively is rewritten to the guide id's exact casing.

```yaml
targets:
  - name: sample_target
    options:
      epg_output:
        lowercase_ids: true
        lowercase_xmltv_display_names: true
    output:
      - type: m3u
      - type: xtream
```

With both options enabled, neutral input values such as `Example.Channel` and `Sample Network` produce a canonical
technical ID of `example.channel` and the following XMLTV output:

```xml
<channel id="example.channel">
  <display-name>sample network</display-name>
</channel>
<programme channel="example.channel">
  <title>Example Programme</title>
</programme>
```

`lowercase_ids` uses ASCII lowercase for technical identifiers. Non-ASCII characters in those IDs remain unchanged.
The canonical visible ID is used consistently for M3U `tvg-id`, Xtream `epg_channel_id`, XMLTV `<channel id>` and
`<programme channel>`, and Short EPG / Stream EPG responses. Target EPG database keys and API lookup keys use the same
target output casing: source case is preserved while the option is disabled, and ASCII lowercase is used after the
option is enabled and the target is refreshed. This keeps existing mixed-case target databases compatible while the
two XMLTV attributes continue to use exactly the same visible value.

`lowercase_xmltv_display_names` uses Unicode lowercase only while serializing XMLTV `<display-name>` values. It takes
effect for subsequent XMLTV responses and normally does not require rebuilding persisted target data. It does not
change playlist or Xtream names, programme titles or descriptions, input data, parser values, caches, or Smart Match
behavior.

Changing `lowercase_ids` requires a full target refresh so persisted playlist and EPG artifacts use the same visible
IDs; a configuration hot reload alone is insufficient. Clients may need to re-index their EPG data once after the
visible IDs change.

---

### Target-wide curation (`curation`)

Curation is operator-configured discovery over content already available in this target. It neither imports new playback
sources nor uses personal watch history, progress, OAuth or recommendations. TMDB Trending works without a Trakt Client ID.
Legacy [`output[].trakt`](#trakt-object-in-xtream-output) remains supported; existing configurations need no migration.

Start with `catalog_selection: full` to retain the ordinary catalog and add Xtream categories for locally available matches:

```yaml
# A target under sources[].targets, linked to your authorized movie/TV inputs.
name: discovery
curation:
  catalog_selection: full
  include_xtream_base_categories: true
  tmdb:
    api:
      access_token: "${env:TMDB_READ_ACCESS_TOKEN}"
    trending:
      - kind: movie
        time_window: week
        limit: 100
        category_name: TMDB Weekly Movies
      - kind: tv
        time_window: day
        limit: 100
        category_name: TMDB Daily TV
output:
  - type: xtream
  - type: m3u
    filename: discovery.m3u
```

Obtain your application's **API Read Access Token** from [TMDB API settings](https://www.themoviedb.org/settings/api).
Configure the raw token without a `Bearer` prefix, preferably through an environment variable. It is sent as a sensitive
Authorization header, never as a query parameter. There is no bundled discovery token, `api_key` alias, configurable TMDB
origin, or fallback to `metadata_update.tmdb`. Discovery credentials and enablement are independent of metadata enrichment.
Missing/blank credentials or values that cannot form an HTTP header leave configuration readable but make an enabled
selector unavailable without a request. Rejected/expired credentials also fail the refresh, rather than yielding an empty feed.

#### Curation policy and source parameters

| Parameter                                | Default  | Meaning                                                                                                                        |
| ---------------------------------------- | -------- | ------------------------------------------------------------------------------------------------------------------------------ |
| `enabled`                                | `true`   | Enables the whole curation block.                                                                                              |
| `catalog_selection`                      | `full`   | `full` retains the eligible catalog; `curated` keeps the union of selected VOD/series subjects and series children, plus Live. |
| `include_xtream_base_categories`         | `true`   | Includes ordinary VOD/Series groups in Xtream alongside projections. Does not affect Live or M3U/STRM grouping.                |
| `trakt`                                  | absent   | Optional source with `enabled`, `api`, `lists`, `charts`; reuses the [Trakt selector parameters](#trakt-parameters).           |
| `tmdb`                                   | absent   | Optional TMDB Trending source.                                                                                                 |
| `trakt.enabled`, `tmdb.enabled`          | `true`   | Disabled sources make no requests and contribute no required selectors.                                                        |
| `tmdb.api.access_token`                  | empty    | Explicit TMDB application Read Access Token, required for an active fetch.                                                     |
| `tmdb.trending`                          | `[]`     | Configured Trending selectors. Each active entry is required.                                                                  |
| `tmdb.trending[].kind`                   | required | `movie` or `tv`; no mixed/person endpoint.                                                                                     |
| `tmdb.trending[].time_window`            | required | `day` or `week`.                                                                                                               |
| `tmdb.trending[].limit`                  | `100`    | Integer **1..=500**: up to this many unique remote references, before local matching.                                          |
| `tmdb.trending[].create_xtream_category` | `true`   | Projects a category in Xtream; false makes the selector selection-only.                                                        |
| `tmdb.trending[].category_name`          | absent   | Nonblank name required for an active projection; retained but unused for selection-only entries.                               |

There is one catalog policy per target, not one per provider or output. `curation.trakt` does not accept its own
`catalog_selection` or `include_xtream_base_categories`. An active projection, or suppression of Xtream base categories,
requires an Xtream output. Projection names involving TMDB must be unique within each media cluster after trimming,
lowercasing and accent removal, including overlaps with Trakt selectors. A Trakt `both` list reserves both clusters;
selection-only and disabled sources reserve neither. Existing Trakt-only and ordinary base-group merging is unchanged.
Category names still participate in alias identity: renaming them does not promise stable virtual IDs.

An enabled non-default policy without active selectors is rejected. An all-default source-less block is a no-op.
Disabling the whole block preserves incomplete category/credential edits without executing them. Required enum fields
(`kind`, `time_window`), unknown-field checks and declaration ownership checks still apply to disabled drafts. `limit` must
remain an integer in range even when the target, block or source is disabled: null, zero, negatives, fractions, quoted
numbers and overflow are errors, not defaults or clamped values. Saving omits the default 100 and retains non-default limits.

#### Bounded discovery, matching and failure behavior

TMDB requests `/3/trending/movie/{day|week}` or `/3/trending/tv/{day|week}`, with `language=en-US&page=p`, sequentially
from page 1. Pagination is internal transport, not operator configuration. There is no remote `limit` parameter, Discover
filtering or details lookup. N counts unique **(movie/TV kind, positive TMDB ID)** references, not local titles, versions,
aliases or episodes. An unavailable local title still consumes a reference; Tuliprox does not keep searching for N matches.

Selection stops at the Nth unique reference, but the entire last response is read and validated, including duplicates and
the suffix beyond N. An invalid record anywhere fails the selector. Duplicates keep the first text and rank. Rank is the
observed row ordinal across actual page lengths, including duplicates, not an ordinal among unique IDs or a fixed page-size
calculation. No extra page is requested after N or a valid end. A valid end before N is also complete.

Each response must echo the requested page and have coherent totals. A short page alone is not an end. Totals may change;
the current page's last-page indication is used without assuming a remote snapshot. An empty response is valid only on
page 1 with zero results and total pages 0 or 1. A later empty page, or a later page with no new IDs (even the last page),
fails rather than publishing a partial prefix. This deliberately conservative rule can reject a legitimately overlapping
page. Trending pagination has empirical support; TMDB's public Trending references do not currently document the `page`
query parameter. If its behavior changes, these checks fail closed, not back to first-page discovery.

Internal guards are independent of `limit` and cannot be configured:

| Resource               | Per request | Per TMDB selector | Shared TMDB acquisition batch per target/run |
| ---------------------- | ----------- | ----------------- | -------------------------------------------- |
| Admitted GET attempts  | 1           | 32                | 128                                          |
| Absolute deadline      | 15 seconds  | 60 seconds        | 180 seconds                                  |
| Decoded bytes consumed | 1 MiB       | 8 MiB             | 32 MiB                                       |

The dedicated configured HTTP profile preserves proxy/authentication, trusted CAs and connect timeout, but always verifies
TLS certificates and hostnames, even when `accept_insecure_ssl_certificates: true`. A TLS-inspecting proxy with an untrusted
certificate cannot complete TMDB discovery until valid CA trust is established. This exception does not change Trakt,
metadata or playback clients. The profile never follows redirects or replays requests. Client construction failures have
no unconfigured fallback. Attempts are counted before
sending, and consumed decoded bytes include duplicate/suffix rows and failed bodies; size detection may consume one extra
byte on failure, never on success. These are not TLS/compressed-byte or total-memory limits. Deadlines cover headers,
decoding and normalization, do not restart per page/chunk, and are checked before success. They bound TMDB acquisition,
not inputs, Trakt, local matching or the entire refresh. Acquisition finishes before local matching. There is no feed
cache or stale-feed fallback. A valid N may not fit these guards: needing another request or byte after exhaustion fails;
completing exactly at a request/byte boundary succeeds. Do not assume 100 references always require five pages or yield
100 matches.

Matching is exact by positive TMDB ID **and** movie/TV kind; there is no title/year fuzzy fallback for TMDB. Local items
without a matching ID are not selected. Distinct local subjects sharing an ID remain distinct; duplicate feed entries keep
the first rank. Day/week selectors keep independent ranks and memberships; their base selection is unioned by local
subject, not remote ID. Changing only the limit preserves surviving subject/alias identities when local UUID and category
name remain unchanged. Remote order applies within each projected category, without globally reordering the base catalog.
Existing target sorting and filters still apply afterwards. M3U and STRM consume selected ordinary entries, not the new
Xtream aliases; HDHomeRun follows its existing underlying output.

All enabled Trakt and TMDB selectors, including selection-only selectors, must complete before publication in **both**
`full` and `curated`. A timeout, resource exhaustion, unsuccessful status, malformed/inconsistent page, invalid ID/media
kind, lack of pagination progress or any redirect prevents changes to finalized target IDs, files, caches and watches. Successful sibling
feeds do not authorize partial publication. The first failed run publishes nothing; later failures retain prior artifacts.
`full` does not make configured discovery optional. Writers remain best-effort after successful curation admission; this
is not a cross-output storage transaction.

A valid initial empty page and a complete selection with **no local matches are successes**, not errors. In `curated`, either can clear
published VOD/Series while retaining eligible Live. This can happen when the library lacks trending titles or TMDB IDs.
Enrichment is separate: rebuild the target after IDs become available. Start with `full` if this narrowing is not intended.

#### Selection-only and mixed sources

M3U/STRM-only targets are supported by explicitly disabling Xtream projection:

```yaml
name: weekly-m3u
curation:
  catalog_selection: curated
  tmdb:
    api:
      access_token: "${env:TMDB_READ_ACCESS_TOKEN}"
    trending:
      - kind: movie
        time_window: week
        limit: 100
        create_xtream_category: false
output:
  - type: m3u
    filename: weekly.m3u
```

To combine sources, add a Trakt source inside the same `curation` block. For example:

```yaml
trakt:
  api:
    api_key: "${env:TRAKT_CLIENT_ID}"
  charts:
    - kind: movies
      chart: popular
      category_name: Trakt Popular Movies
      tmdb_only: true
```

Both providers read the same eligible pre-projection catalog. In `curated`, their selected subjects are unioned once for
normal outputs; each projected Xtream category retains its own memberships/rank. Either provider failing blocks the run.

#### Explicit migration and Source Editor

At most one non-null declaration surface is allowed: `target.curation` **or** legacy `output[].trakt`. Declaring both is
an error even if one is disabled, empty or uses only defaults. Null is equivalent to absence. There is no implicit merge,
precedence or automatic migration.

To migrate an existing Trakt target deliberately:

1. Move its whole-block `enabled`, `catalog_selection` and `include_xtream_base_categories` to `target.curation`.
2. Move its `api`, `lists` and `charts` into `curation.trakt`; leave this source enabled (the default).
3. Remove `output[].trakt`. Leave the rest of the output configuration in place.

This preserves the original policy, including a globally disabled block, and the legacy matching/category identity rules.
Equivalent canonical Trakt-only configurations keep their existing aliases/virtual IDs. Add TMDB only after deliberately
choosing the shared policy; all newly enabled selectors become required.

The new block is YAML-owned. Source Editor shows a read-only target summary, preserves the block when editing other
fields, and hides legacy Trakt controls on its connected outputs. Edit provider/policy settings in YAML; there is no TMDB
query-builder or migration wizard. Read/save/reload preserves configured meaning and ownership, not YAML formatting or
spelling of defaults/aliases. Backend validation still rejects conflicting declarations introduced by graph edits.

#### TMDB attribution and usage terms

The dashboard version card's **Credits** button displays an approved TMDB logo and the required notice:

> This product uses the TMDB API but is not endorsed or certified by TMDB.

The developer API is free for non-commercial use with attribution. Commercial deployments must assess TMDB's commercial
licensing requirements; configuring a token does not grant unrestricted commercial use or rights to playback content.
See the [TMDB FAQ](https://developer.themoviedb.org/docs/faq),
[branding guidance](https://www.themoviedb.org/about/logos-attribution) and
[commercial API information](https://www.themoviedb.org/api-for-business).

### 3.2.7 Output Formats (`output`)

A target can be exported to multiple formats simultaneously. The target-level filter, rename, mapping, and sort
logic are applied first, and each output then formats the result differently. The built-in types are `xtream`, `m3u`,
`strm`, and `hdhomerun`; [`type: plugin`](../plugins/events-notifications-inputs.md#output-providers) uses a plugin
renderer. Output types are independent of input types.

> **Note:** Output-specific filters are applied **after all transformations have completed**.
> Therefore, any filter inside an individual output block must refer to the **final playlist state**.

#### Output Block Parameters

Every output block contains at least:

| Parameter | Type   | Required | Default | Technical Impact & Background                                                                                                                                                                        |
| :-------- | :----- | :------: | :------ | :--------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `type`    | Enum   | Yes      |         | Output format: `xtream`, `m3u`, `strm`, `hdhomerun` or `plugin`. This controls how the final target catalog is served or written.                                                                    |
| `filter`  | String | No       |         | Optional output-level filter applied after all target transformations. This allows Tuliprox to derive specialized output subsets from the same target without duplicating upstream processing logic. |

**Specific Output Properties** are defined for each type:

### 1. Type `xtream`

```yaml
output:
  - type: xtream
    skip_live_direct_source: true
    skip_video_direct_source: true
    skip_series_direct_source: true
    update_strategy: instant
    trakt:
      enabled: true
      catalog_selection: curated
      include_xtream_base_categories: true
      api:
        # Despite the compatible field name, this value is the Trakt Client ID.
        api_key: "${env:TRAKT_CLIENT_ID}"
        version: "2"
        url: "https://api.trakt.tv"
        user_agent: "Mozilla/5.0"
      lists:
        - user: "gary"
          list_slug: "latest-tv"
          category_name: "Trending TV"
          create_xtream_category: true
          content_type: series
          fuzzy_match_threshold: 80
```

#### `xtream` Parameters

| Parameter                   | Type   | Required | Default   | Technical Impact & Background                                                                                                                                                                         |
| :-------------------------- | :----- | :------: | :-------- | :---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `type`                      | Enum   | Yes      |           | Must be `xtream`. Generates an Xtream-compatible API output backed by Tuliprox's processed data model.                                                                                                |
| `skip_live_direct_source`   | Bool   | No       | `true`    | If `true`, Tuliprox ignores provider `direct_source` values for live content. This keeps playback under Tuliprox's delivery logic and avoids client behavior differences caused by bypass URLs.       |
| `skip_video_direct_source`  | Bool   | No       | `true`    | If `true`, Tuliprox ignores provider `direct_source` values for movies/VOD. This improves consistency across clients that otherwise may bypass Tuliprox for video playback.                           |
| `skip_series_direct_source` | Bool   | No       | `true`    | If `true`, Tuliprox ignores provider `direct_source` values for series entries. This ensures Tuliprox stays in control of series playback URL generation and proxy behavior.                          |
| `update_strategy`           | Enum   | No       | `instant` | `instant` writes changes immediately, while `bundled` batches write operations. This directly trades off freshness versus disk I/O load during background metadata enrichment and output maintenance. |
| `trakt`                     | Object | No       |           | Trakt.tv target-wide catalog selection and Xtream category-projection block.                                                                                                                          |
| `filter`                    | String | No       |           | Optional output-level filter for the Xtream export only. Useful when the same target should expose different subsets to different output formats.                                                     |

> **Note:** IPTV players vary in how they resolve streams: some use the direct-source attribute, while others
> reconstruct URLs
> from server metadata. To ensure Tuliprox maintains control over the stream routing (Proxy/Redirect),
> the Direct Source Handling (skip_*_direct_source) attributes default to true.
>
> **⚠️ Warning:** Setting `skip_*_direct_source` to `false` forces the player to use the provider's original
`direct-source` URL.
> This effectively **bypasses Tuliprox**, which will disable internal features like connection tracking,
> IP masking, and failover logic for those streams.

#### `trakt` Object in Xtream Output

This is the compatible legacy declaration. For TMDB or combined sources use
[target-wide `curation`](#target-wide-curation-curation) instead; do not declare both surfaces on one target.

Trakt.tv is an online platform for tracking, organizing, and discovering movies and TV shows. Tuliprox evaluates every
configured list and chart against the target's merged, deduplicated VOD and series catalog. The resulting exact-entry
memberships can select the target-wide catalog and independently create compatibility alias categories in Xtream.

You can define a `Trakt` config like

```yaml
inputs:
  - name: my_xtream_input
    type: xtream
    options:
      resolve_series: false
      resolve_vod: false

sources:
  - inputs:
      - my_xtream_input
    targets:
      - name: iptv-trakt-example
        filter: 'Group ~ ".*"'
        output:
          - type: xtream
            skip_live_direct_source: true
            skip_video_direct_source: true
            skip_series_direct_source: true
            trakt:
              enabled: true
              catalog_selection: curated
              include_xtream_base_categories: true
              api:
                # Despite the compatible field name, this value is the Trakt Client ID.
                api_key: "${env:TRAKT_CLIENT_ID}"
                version: "2"
                url: "https://api.trakt.tv"
                user_agent: "Mozilla/5.0"
              lists:
                - user: "linaspurinis"
                  list_slug: "top-watched-movies-of-the-week"
                  category_name: "📈 Top Weekly Movies"
                  create_xtream_category: true
                  content_type: vod
                  fuzzy_match_threshold: 80
                - user: "garycrawfordgc"
                  list_slug: "latest-tv-shows"
                  create_xtream_category: false
                  content_type: series
                  fuzzy_match_threshold: 80
              charts:
                - kind: movies
                  chart: trending
                  category_name: "🔥 Trending Movies"
                  create_xtream_category: true
                  tmdb_only: true
                - kind: shows
                  chart: popular
                  category_name: "⭐ Popular Shows"
                  tmdb_only: true
```

This example selects one catalog for the target: all Live entries plus VOD/series roots selected by at least one Trakt
selector, including the selected series' episode closure. The first list and both charts also create named Xtream alias
categories. The second list is selection-only and therefore needs no `category_name`. M3U and STRM outputs on the same
target receive selected normal entries, never those Xtream aliases.

The serialized field remains `api.api_key` for configuration compatibility, but its value is the Client ID of your
Trakt API application and is sent in the `trakt-api-key` header. Tuliprox does not bundle a Client ID and never falls
back to another identity. Creating Trakt API applications currently requires active VIP membership. A `403 Forbidden`
response only means that Trakt denied the request; check both the configured Client ID and access to the requested
resource rather than assuming that every `403` proves a particular account state.

Every enabled list and chart is required for one refresh. A missing or invalid Client ID makes no request; credential,
transport, status, JSON, interrupted-pagination, or truncated-pagination failures stop that target before IDs, files,
caches, or watches are changed. A complete response with zero references, or with no local matches, remains successful.
With `catalog_selection: curated`, that complete result clears VOD/Series while preserving Live. A disabled block, or a
source-less block whose policies all use their defaults, remains a no-op. Input quality/force decisions are resolved
before this boundary: curation cannot make an unauthorized empty input publishable, and even force-authorized emptiness
waits for every required selector to complete. After a complete curation result enters publication, independent writer
failures retain the existing best-effort cross-output behavior and are reported as writer failures rather than as Trakt
source failures.

##### Trakt Parameters

| Parameter                         | Type    | Required    | Default                | Technical Impact & Background                                                                                               |
| :-------------------------------- | :------ | :---------: | :--------------------- | :-------------------------------------------------------------------------------------------------------------------------- |
| `enabled`                         | Bool    | No          | `true`                 | Enables Trakt curation. Disabled blocks may retain incomplete editor values without running selectors.                      |
| `catalog_selection`               | Enum    | No          | `full`                 | `full` keeps the complete eligible target catalog; `curated` keeps all Live plus selected VOD/Series and series children.   |
| `include_xtream_base_categories`  | Bool    | No          | `true`                 | Includes normal VOD/Series categories in Xtream independently of catalog selection and alias-category creation.             |
| `api.api_key`                     | String  | Yes         |                        | Compatible field containing the explicit Trakt Client ID, for example `${env:TRAKT_CLIENT_ID}`.                             |
| `api.version`                     | String  | No          | `"2"`                  | API version header value.                                                                                                   |
| `api.url`                         | String  | No          | `https://api.trakt.tv` | Base API URL for Trakt requests.                                                                                            |
| `api.user_agent`                  | String  | No          |                        | Optional `User-Agent` for Trakt requests.                                                                                   |
| `lists[].user`                    | String  | Yes         |                        | Trakt username owning the list.                                                                                             |
| `lists[].list_slug`               | String  | Yes         |                        | Trakt list slug within the user's namespace.                                                                                |
| `lists[].create_xtream_category`  | Bool    | No          | `true`                 | Creates a category-scoped Xtream alias projection. `false` keeps the list as a required selection-only selector.            |
| `lists[].category_name`           | String  | Conditional |                        | Required and non-blank only when `create_xtream_category` is `true`; a saved value is preserved while creation is disabled. |
| `lists[].content_type`            | Enum    | Yes         |                        | `vod`, `series`, or `both`; direct matching uses VOD/series roots, never episode titles.                                    |
| `lists[].tmdb_only`               | Bool    | No          | `false`                | Accepts only exact TMDB-id matches, disabling title/year fuzzy fallback.                                                    |
| `lists[].fuzzy_match_threshold`   | Integer | No          |                        | Fuzzy title-match threshold when `tmdb_only` is not enabled.                                                                |
| `charts[]`                        | List    | No          | `[]`                   | Public, non-OAuth Trakt chart definitions.                                                                                  |
| `charts[].kind`                   | Enum    | Yes         |                        | `movies` or `shows`; the documented singular/VOD/series aliases remain accepted.                                            |
| `charts[].chart`                  | Enum    | Yes         |                        | Public chart; currently `trending` or `popular`.                                                                            |
| `charts[].create_xtream_category` | Bool    | No          | `true`                 | Creates the chart's named Xtream alias; `false` leaves it as a required selection-only selector.                            |
| `charts[].category_name`          | String  | Conditional |                        | Required and non-blank only when `create_xtream_category` is `true`.                                                        |
| `charts[].tmdb_only`              | Bool    | No          | `false`                | Accepts only exact TMDB-id matches.                                                                                         |
| `charts[].fuzzy_match_threshold`  | Integer | No          |                        | Fuzzy title-match threshold when `tmdb_only` is not enabled.                                                                |

Existing configurations omit all three new policy controls and therefore retain Case A behavior: `full` catalog,
Xtream base categories, and one category for every configured selector. Filters at `filter.persist` and inside output
blocks run on their concrete post-projection appearance; they can hide an appearance but cannot reintroduce a subject
that was absent from the eligible catalog.

The `charts[]` MVP intentionally supports only public, non-OAuth Trakt charts. User-specific recommendations and
account-scoped history feeds are not fetched by this block.

### 2. Type `m3u`

```yaml
output:
  - type: m3u
    filename: custom_playlist.m3u
    include_type_in_url: false
    mask_redirect_url: false
    filter: 'Type = live'
```

#### `m3u` Parameters

| Parameter             | Type   | Required | Default | Technical Impact & Background                                                                                                                                                                                                                               |
| :-------------------- | :----- | :------: | :------ | :---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `type`                | Enum   | Yes      |         | Must be `m3u`. Generates a traditional playlist file suitable for IPTV players and related clients.                                                                                                                                                         |
| `filename`            | String | No       |         | Optional custom output filename. This affects how Tuliprox writes or exposes the generated playlist artifact.                                                                                                                                               |
| `include_type_in_url` | Bool   | No       | `false` | If enabled, Tuliprox adds the stream type (`live`, `movie`, `series`) into generated stream URLs. This can improve downstream routing clarity and compatibility with clients that distinguish path structure by media type.                                 |
| `mask_redirect_url`   | Bool   | No       | `false` | If enabled, Tuliprox uses URLs from `api-proxy.yml` for users operating in `redirect` proxy mode. This is important for multi-provider failover or cycling setups where exposing the provider URL directly would bypass Tuliprox's routing logic too early. |
| `filter`              | String | No       |         | Optional M3U-only post-transformation filter. This allows M3U consumers to receive a narrower subset than other output formats derived from the same target.                                                                                                |

> **Note:** `mask_redirect_url` should be enabled if you use multiple providers and want Tuliprox to preserve
> redirect-mode
> routing and cycling behavior without exposing the direct upstream endpoint in the initial playlist URL.

#### M3U Catchup & Archive Support

M3U output is generated from the target catalog; it does not require or import an upstream M3U playlist. When target
items carry catchup metadata, the generated playlist can publish the following attributes:

* `catchup`
* `catchup-days`
* `catchup-source`
* `catchup-time`
* `catchup-correction`
* `catchup-type`
* unknown attributes whose names start with `catchup-`

When an output keeps direct provider URLs, the catchup metadata is written unchanged. For reverse-proxied outputs,
Tuliprox replaces supported provider templates with authenticated local URLs. The provider URL and its credentials are
not included in the generated catchup URL.

The template modes `default`, `append`, `shift`, `xc`, `fs`, and `vod` are supported. An unknown mode can still be
proxied when it supplies an explicit source template. Without a usable template, Tuliprox preserves the metadata but
cannot create a local catchup URL.

Native Flussonic playback is available for both HLS and MPEG-TS:

* HLS uses `.m3u8` archive, relative-timeshift, and absolute-timeshift paths.
* MPEG-TS uses absolute-timeshift `.ts` paths.
* Flat archive requests generated by TiviMate and nested Flussonic archive paths are accepted.
* A live item with a `timeshift` value but no catchup block is treated as Flussonic-style catchup.

For HLS archives, Tuliprox carries the archive start parameter into same-origin child playlists when the child does not
already contain one. It does not add archive parameters to media segments, encryption keys, or initialization files.

When API server information is available, the generated `#EXTM3U` header contains `url-tvg` and `x-tvg-url`. Both point
to the authenticated Tuliprox XMLTV endpoint for the playlist user; a provider-supplied `url-tvg` value is not forwarded.

Tuliprox can write a per-channel `#EXTVLCOPT:http-user-agent` directive when an item carries that value and the output
contains a direct provider URL. For rewritten URLs, the value is kept internal and applied to the upstream HLS or
MPEG-TS request instead of being exposed in the playlist. Disabling the `User-Agent` header through the reverse-proxy
header settings takes precedence.

### 3. Type `strm`

```yaml
output:
  - type: strm
    directory: /media/strm
    username: local_user
    style: jellyfin
    flat: true
    cleanup: false
    underscore_whitespace: false
    add_quality_to_filename: true
    use_metadata: false
    strm_props:
      - "#KODIPROP:seekable=true"
      - "#KODIPROP:inputstream=inputstream.ffmpeg"
    filter: 'Type = vod'
```

Generates local `.strm` files for Emby, Jellyfin, or Kodi-based library ingestion.

> **Upgrade note:** `style: plex` is no longer supported. Existing STRM targets must switch to `kodi`,
> `emby`, or `jellyfin`, for example `style: plex` -> `style: jellyfin`. For Plex use cases, use the
> `hdhomerun` integration instead. Leaving `style: plex` in the configuration will fail validation.

#### `strm` Parameters

| Parameter                 | Type   | Required | Default | Technical Impact & Background                                                                                                                                                                                                             |
| :------------------------ | :----- | :------: | :------ | :---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `type`                    | Enum   | Yes      |         | Must be `strm`. Generates filesystem-based `.strm` references instead of a network playlist format.                                                                                                                                       |
| `directory`               | String | Yes      |         | Target directory where `.strm` files are written. This is the root Tuliprox manages for exported media stubs and must be chosen carefully to avoid overlap with real media directories.                                                   |
| `username`                | String | No       |         | Optional username context used when generating stream references. This affects which user-specific URL or access context Tuliprox embeds into the exported `.strm` files.                                                                 |
| `underscore_whitespace`   | Bool   | No       | `false` | Replaces whitespace with `_` in paths and filenames. This improves compatibility with environments or scrapers that prefer filesystem-safe, normalized naming.                                                                            |
| `cleanup`                 | Bool   | No       | `false` | If enabled, Tuliprox removes orphaned output files from the STRM directory. This keeps the export directory synchronized with the target, but can delete files if the directory points to an existing media folder.                       |
| `style`                   | Enum   | Yes      |         | Naming convention for the output structure. Supported values: `kodi`, `emby`, `jellyfin`. This affects scraper compatibility and how downstream media servers identify titles.                                                            |
| `flat`                    | Bool   | No       | `false` | If enabled, Tuliprox creates a flatter directory structure. This changes how categories and group information are represented on disk and can simplify some media-server imports.                                                         |
| `strm_props`              | List   | No       |         | Stream property lines inserted into `.strm` files, mainly for Kodi player behavior. This allows low-level playback hints to be embedded directly into generated files.                                                                    |
| `add_quality_to_filename` | Bool   | No       | `false` | Appends detected media quality tags such as `[1080p 4K HEVC HDR]` to the filename. This improves visibility in library UIs but depends on prior probing/enrichment data being available.                                                  |
| `use_metadata`            | Bool   | No       | `false` | Uses the media metadata name for STRM filenames and folders. By default, the target's processed title is used, so rename and mapping rules affect the generated paths. If metadata has no name, the processed title remains the fallback. |
| `filter`                  | String | No       |         | Optional STRM-only output filter. Useful when only a subset of the target should be materialized as filesystem entries.                                                                                                                   |

#### Supported `style` Conventions

* **Kodi:** `Movie Name (Year) {tmdb=ID}/Movie Name (Year).strm`
* **Emby:** `Movie Name (Year) [tmdbid=ID]/Movie Name (Year).strm`
* **Jellyfin:** `Movie Name (Year) [tmdbid-ID]/Movie Name (Year).strm`

##### Kodi-Specific Behavior

If `style: kodi` is selected:

* `#KODIPROP:seekable=true|false` is added automatically
* if `strm_props` is not specified, Tuliprox additionally sets:
  * `#KODIPROP:inputstream=inputstream.ffmpeg`
  * `#KODIPROP:http-reconnect=true`

> **⚠️ Warning:** If `cleanup` is enabled, do **not** point `directory` at a real media library folder.
> Tuliprox may delete files that are no longer part of the generated target.

### 4. Type `hdhomerun`

```yaml
output:
  - type: hdhomerun
    device: hdhr1
    username: local_user
    use_output: xtream
```

This binds the target to a configured HDHomeRun virtual tuner device from `config.yml`.

#### `hdhomerun` Parameters

| Parameter    | Type   | Required | Default | Technical Impact & Background                                                                                                                                                                |
| :----------- | :----- | :------: | :------ | :------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `type`       | Enum   | Yes      |         | Must be `hdhomerun`. Exposes the target through Tuliprox's HDHomeRun emulation layer for tuner-style discovery by clients such as Plex or Jellyfin.                                          |
| `device`     | String | Yes      |         | Must match a device name defined in `config.yml`. This links the playlist target to a specific emulated tuner endpoint.                                                                      |
| `username`   | String | Yes      |         | Must match a user from `api-proxy.yml`. This determines which account context, access restrictions, and connection limits apply when clients consume the lineup through the tuner interface. |
| `use_output` | Enum   | No       |         | Selects whether the HDHomeRun stream URLs are based on `m3u` or `xtream` output behavior. This affects how playback URLs are generated and which delivery semantics back the tuner lineup.   |

---

### 3.2.8 Favourites (`favourites`)

`favourites` lets you duplicate final transformed channels into dedicated favorite groups **after**
filtering, renaming, mapping, and other transformations are complete.

```yaml
favourites:
  - cluster: series
    group: "My Favourites"
    filter: 'Name ~ "Cinema"'
    match_as_ascii: true
```

#### `favourites` Parameters

| Parameter        | Type   | Required | Default | Technical Impact & Background                                                                                                                                                                  |
| :--------------- | :----- | :------: | :------ | :--------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `cluster`        | String | No       |         | Optional logical cluster, for example `series`. This influences how Tuliprox groups the duplicated entries internally for output generation.                                                   |
| `group`          | String | Yes      |         | Name of the favorite group created in the final playlist. This adds a curated access path without removing the original group membership.                                                      |
| `filter`         | String | Yes      |         | Filter expression selecting which final entries should be duplicated into the favorites group. This operates on the transformed end state rather than the original raw input.                  |
| `match_as_ascii` | Bool   | No       | `false` | If enabled, Tuliprox normalizes accented characters during matching. This improves filter matching robustness across multilingual names while preserving the original visible title in output. |

---

### 3.2.9 Watch (`watch`)

For each target with a *unique name*, you can define watch entries. Each entry is a regex matched against final group
names and says which changes to report:

| `on` value      | Reported change                                                |
| :-------------- | :------------------------------------------------------------- |
| `channels`      | Channels added to or removed from a matching group.            |
| `group_added`   | A matching group appeared that was not in the previous update. |
| `group_removed` | A group that matched in the previous update is gone.           |

An entry is either a plain string, which means `on: [channels]`, or a map with `pattern` and `on`:

```yaml
watch:
  # Short form: channel changes in all German sports groups.
  - "^DE Sport.*"
  # Report new 4K/UHD groups only.
  - pattern: "(?i)\\b(4K|UHD)\\b"
    on: [group_added]
  # Report every group that disappears.
  - pattern: ".*"
    on: [group_removed]
  # Event groups: appearing, disappearing and their channel changes.
  - pattern: "^Event.*|^PPV.*"
    on: [channels, group_added, group_removed]
```

The first update of a target only records the current state; changes are reported from the second update on. All
changes of one update arrive as a single `playlist.watch.changed` event.

A `playlist.watch.unmatched` warning is sent for entries that watch `channels` (without `group_added`) and match no
group. Entries waiting for a group to appear, or reporting only removals, never trigger it.

#### `watch` Parameters

| Parameter | Type           | Required | Default      | Technical Impact & Background                                         |
| :-------- | :------------- | :------: | :----------- | :-------------------------------------------------------------------- |
| `pattern` | String (Regex) | Yes      |              | Regex matched against final group names.                              |
| `on`      | List           | No       | `[channels]` | Any of `channels`, `group_added`, `group_removed`. Must not be empty. |

> **Note:** `watch` is especially useful for monitoring premium groups, VOD collections,
> or unstable provider segments where additions and removals should generate operational alerts.
> **Processing order:** watch evaluation runs only after `persist_playlist` succeeds. If persistence fails, watch
> evaluation is skipped and no watch events are emitted for that target on that update.
