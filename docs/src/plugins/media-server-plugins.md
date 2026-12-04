# Media-server input plugins are not supported

This fork does not accept plugin-provided media-server inputs. Existing `type: plugin` inputs are rejected, not
converted. Use a built-in [Jellyfin or Emby input](../configuration/source.md#27-media-server-inputs-jellyfin-emby) if
that server hosts your library.

A package may still declare `input.fetch` or `media.fetch` for ABI compatibility. The host keeps the manifest and
export checks it needs for mixed plugins, but it never binds or dispatches those exports: the hook list, install review
and source editor omit them, and a plugin that only provides an input has nothing to run.

Plugins can still [render target outputs](./events-notifications-inputs.md#output-providers), extend the
[playlist pipeline](./hooks.md), and contribute [Web UI panels](./custom-ui.md).
