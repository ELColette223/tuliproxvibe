# Tuliprox documentation index

- [Book contents](src/SUMMARY.md): full navigation for operation, configuration, and development.
- [Source and target configuration](src/configuration/source.md): Xtream and Xtream Batch accounts, Jellyfin/Emby catalogs,
  provider failover, output formats, Source Editor save rules, connected-input Mixer catalogs,
  [Mixer Target](src/configuration/source.md#mixer-target-targetsmix) (`targets[].mix`), a Target that unifies Xtream Inputs,
  [Mixer canvas wiring](src/configuration/source.md#mixer-canvas-wiring) of the previous format (`input_refs`, `targets`), and
  [Mixer feed delivery](src/configuration/source.md#mixer-feed-delivery) to Targets during playlist updates.
- [Main configuration](src/configuration/config.md): API, proxy, logging, schedules, messaging, and web UI.
- [Connection handling internals](src/configuration/connection-handling-runtime-internals.md): playback and Mixer probe
  provider admission.
- [REST API cookbook](src/rest-api-cookbook.md): authentication, admin, playlist management, and streaming requests.
- Completion-guarded provider allocations: internal preemption, completion tokens, and capacity wakeups.
  [Session implementation notes](src/configuration/connection-handling-session-implementation-notes.md#completion-guarded-provider-allocations).
- [DVR and recording library](src/operator/dvr.md): recording rules, storage, and playback.
- [Plugin platform](src/plugins/quickstart.md): configuration, extension hooks, and output setup.
- [Mixer checkout](src/operator/mixer-checkout.md): build, test, and save a Live Mixer and pending canvas edits together.
- [Playlist Stats and Mixer status](src/operator/playlist-analytics.md): published Live inventory, retained origin tests,
  QoS recommendations, and server summaries for a selected Mixer Target.
- [Frontend Mixer checkout draft](src/build-and-deploy.md#mixer-checkout-draft): view, playlist read, model, and tests.
- [Local Alpine Docker preview](src/build-and-deploy.md#local-alpine-preview-without-the-plugin-runtime): plugin-free build,
  Cargo job limits, pinned frontend tools, and Docker cache diagnostics.
