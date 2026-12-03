# Sample configuration

`source.yml` has a disabled Xtream input and example targets with independent Xtream, M3U and HDHomeRun outputs. The
source example itself does not require any environment variables or real provider credentials. To use it, replace
`xtream-demo`'s reserved `.invalid` URL and example credentials with your authorized account details, then enable it.
Use `.env.example` as a guide if you prefer environment references. Replace the example player and Web UI credentials
before exposing the server.

For an Xtream account pool, use `type: xtream_batch` with a local `batch://` CSV. `xtream_aliases.csv` shows the
column layout; replace its placeholder rows in a private copy. For the full reference, including Jellyfin and Emby,
see [Inputs and targets](../docs/src/configuration/source.md).

## Login user credentials

The `user.txt` file uses the format `username:argon2_hash[:group1,group2,...]`:

- `test:test.secret` (no groups = defaults to `admin`)
- `nobody:nobody.secret`

Generate password hashes with `tuliprox --genpwd`.

## RBAC groups

The optional `groups.txt` file defines permission groups in `group_name:permission1,permission2,...` format.
See the [Config Reference](../docs/src/configuration/config.md) for the full permission list and file format.
