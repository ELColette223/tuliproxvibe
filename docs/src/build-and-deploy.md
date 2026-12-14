# 🛠️ Build & Deploy (For Professionals)

This guide covers advanced topics for developers and professionals who want to compile Tuliprox from source code,
generate the documentation locally,
build custom Docker images, or deploy full ecosystem stacks.

## System Architecture

Tuliprox is built for extreme performance and modularity, consisting of three core components:

* **Rust Backend:** A high-performance, asynchronous engine handling stream brokering, metadata enrichment, and playlist
  processing.
* **Yew/WebAssembly Frontend:** A reactive management interface compiled to highly optimized WASM.
* **Static Assets:** Documentation and UI assets served directly from the configured web root.

The repository ships with various helper scripts located under `bin/` to simplify cross-platform toolchain setups:

* `bin/build_docs.sh`: Script to handle mdBook generation.
* `bin/build_fe.sh`: The shared entry point for building docs plus frontend assets.
* `bin/build_local.sh`: Compiles the backend locally.
* `bin/build_docker.sh`: Builds the release bundles and the Docker images.

Releases are built by CI. Every merge into `master` raises the minor version, tags the release and publishes a
GitHub release with one bundle per platform: `x86_64` and `aarch64` Linux (musl), `armv7` Linux (musl) and `x86_64`
Windows. Each bundle contains the binary, the Web UI (`web/`) and the `resources/` directory, the same files as the
Docker image. GitHub attaches the source code archives itself.

This project uses a `Makefile` to automate development tasks, tool installations, and build processes. This ensures a
consistent
environment across different machines.

**Tool installations:**

* `make install-tools`: Full Setup: Installs Rustup, Cross, Trunk, wasm-bindgen, cargo-edit, mdBook, and markdownlint.
* `make rustup`: Installs the Rust toolchain and Cargo.
* `make cross`: Installs cross for multi-platform compilation.
* `make trunk`: Installs trunk for managing frontend builds.
* `make wasm-bindgen`: Installs the CLI tool for WebAssembly bindings.
* `make cargo-set-version`: Installs cargo-edit for version management.
* `make mdbook`: Installs mdBook for documentation generation.
* `make markdownlint`: Installs markdownlint-cli2 (requires Node.js/npm).

**Testing & Linting**:

* `make test`: Runs all workspace tests using the Stable toolchain.
* `make lint`: Runs clippy to find common mistakes and improve code quality.
* `make lint-fix`: Automatically applies clippy suggestions (where possible).
* `make markdown-lint`: Checks all .md files for formatting consistency.
* `make i18n-check`: Reports every locale whose translation keys differ from `en.json`. Requires
  [jq](https://jqlang.org), which `make install-tools` does not install (for example `sudo apt install jq` or
  `brew install jq`).
* `make pre-merge-check`: Verifies a merged tree: architecture gates, clippy, locale keys, and all workspace tests.

**Formatting**:

We use specific Nightly rules to ensure the code style remains consistent across the project.

* `make fmt`: Formats all code in the workspace.
* `make fmt-check`: Verifies if the code is correctly formatted (used in CI).

---

## 1. Documentation Delivery & Generation

Tuliprox embeds its own documentation directly into the Web UI. The documentation workflow is completely Markdown-based
to fit naturally into a Rust
project, avoiding the overhead of a full Node/React documentation stack.

**How it works:**

1. Write docs as Markdown in `docs/src`.
2. Generate static HTML with `mdBook` into `frontend/build/docs`.
3. Copy the generated site into `frontend/dist/static/docs` during the web build.

This gives you editable source files in Git without committing hand-written HTML.

### Main Build Commands (`make`)

Ensure you have `mdBook` installed (`cargo install mdbook`).

| Command           | Purpose                                                                                                                      |
|:------------------|:-----------------------------------------------------------------------------------------------------------------------------|
| `make docs`       | Builds only the static documentation via mdBook.                                                                             |
| `make docs-serve` | Serves the documentation locally on a dev port with live-reload.                                                             |
| `make web-dist`   | Builds the frontend WASM app (via Trunk) and the docs together. Copies the docs into the frontend dist folder automatically. |

---

## 2. Building the Frontend

### WASM Optimization (`wasm-opt`)

Wasm optimization is handled by Trunk during the build (configured via `data-wasm-opt` in `index.html`). Trunk requires
a compatible `wasm-opt`
binary in your system `PATH`.

**Recommended local setup script sequence:**

```bash
# Installs a specific version of wasm-tools locally in the repo
./bin/install_wasm_tools.sh 128

# Add it to the PATH
export PATH="$PWD/.tools/wasm-tools/version_128/bin:$PATH"

# Build the optimized release frontend
./bin/build_fe.sh release
```

### Mixer checkout draft

[Mixer checkout](operator/mixer-checkout.md) opens from a Mixer Target on the Source Editor canvas, not from the Home menu
or a Target form. A Mixer Target is a `ConfigTargetDto` whose `mix` is present. It is a Target block
(`BlockType::TargetMixer`, so `is_target()` is true) that `can_connect` lets only the Xtream input tile feed.
`mixer_target_selection` in `editor_view.rs` builds the checkout selection: the connected Xtream Inputs, a draft from
the Target's `mix`, and `target_block`, the canvas address of the Target. `SourceMixerPanel`
(`frontend/src/app/components/source_editor/mixer_panel.rs`) is an overlay keyed by that selection; it mounts
`MixerCheckoutView` with the live Input wires. **Save** in Confirmation calls `mixer_target_save`: the reviewed block
stands in only while the Sources payload is built and is put back at once, so the canvas is not changed and Cancel still
discards the checkout. The returned `(BlockFormToken, BlockInstance)` commit travels with the payload through
`submit_canvas` and is applied with `apply_block_form` only when Sources accepts the save (after the POST succeeds, or
at once for a setup draft). Only a never-saved Target also takes the checkout name. A Mixer saved by the previous format is a
`BlockType::Mixer` block with `target_block: None`: it opens no checkout, cannot be duplicated, and is saved unchanged.
The storage index identifies the Source holding the Target. `PlaylistService::get_saved_live_input` reuses
`POST /api/v1/playlist/live` with `PlaylistRequest::Input`, without Explorer overlays, VOD/Series reads, or a playlist
update. **Open catalogs**, individual opens or retries, and the global search share a three-request worker. A request
is queued only once until it completes; responses from an invalidated scope cannot replace a new catalog.

* The draft starts at Channels. A new Mixer has a blank name, and an existing Target is renamed in **Target options**.
  The searchable selector and previous/next controls in `channels.rs` use checkout-local `ChannelId`s, independent
  of display names. Normal selection leaves the search and catalog viewports alone; name editing opens on creation,
  an explicit rename or a name validation error. Stream toggles check the catalog generation and active channel;
  moving or removing an origin matches the exact `(input, stream ID)` pair on the active channel. New origins are
  appended. Moving them changes only draft priority until the reviewed configuration is saved.
* Back and Next remain, but any step in the header can open directly. Opening Test does not validate or measure the
  draft; a requested probe checks only the selected origin. Entering Confirmation checks the whole draft, focuses the
  offending field on error, and never calls Save. Zero channels are allowed; a channel that exists
  needs a nonblank name and at least one origin. Category references match final channel names exactly.
* **Test channel**, **Test source**, and **Retry** are explicit actions that call `POST /api/v1/config/mixer/probe`
  per origin. `probes.rs` runs up to four requests at once and scopes the queue and Fetch abort signal to the Test step,
  authenticated session and exact config snapshot. Once the endpoint rejects the session or scope
  (`401`/`403`/`412`/`428`), that worker stops sending the requests still queued and fails them locally. `probes.rs`
  also renders structured failures and the API's optional QoS classification, rather than inferring a class from
  rounded display values. The route (`backend/app/src/api/endpoints/v1_api_config/mixer_probe.rs`, log target
  `tuliprox::api::endpoints::v1_api_config::mixer_probe`) writes the [probe outcome](rest-api-cookbook.md#test-a-mixer-live-candidate).
  `MixerProbeTransport` carries the static redirect detail with the error; the route logs it with the matching Input
  and does not serialize it to the client. `state.rs` tracks attempts by Source, input, stream ID and playlist scope
  revision: a late response cannot replace a newer retry,
  and choosing a different channel does not cancel work.
  `probe_source_index` keeps the owner's index when it lists the Input; otherwise it requires a unique saved `input_refs`
  Source, with no global Input search. Each request requires `SourceWrite` and sends the **playlist scope revision**
  (`X-Tuliprox-Playlist-Scope-Revision`) as `If-Match`.
* **Review draft** advances to Confirmation through `continue_without_probe()`. It checks the draft without running
  a probe, requiring a successful result, or writing configuration. Leaving Test discards its results. `back()` retains
  the DTO. A channel edit returns to Channels and a category edit from Test returns to Categories. To edit from
  Confirmation, go back first.
* **Save** is a separate Confirmation action gated by `SourceWrite`. `mixer_target_save` combines the reviewed mix
  with the current graph, then the Source Editor sends one `ConfigService::save_sources` request with the
  editor snapshot's **Source-file revision** in `If-Match` (`X-Tuliprox-Sources-Revision`). A missing or locally
  mismatched revision blocks the request. The server checks it under the Source write lock: a mismatch returns
  **HTTP 409 Conflict**, not the probe's 412; a missing `If-Match` returns HTTP 428. A rejected save leaves the draft
  open and does not retry. The save includes pending edits to other blocks, but does not trigger a playlist update.
* `ConfigService::playlist_scope_for` and `sources_revision_for` look up different revisions for the exact delivered
  `Rc<AppConfigDto>`. `ConfigContext` must propagate a refreshed snapshot even if its values compare equal, so the
  view can check each revision against the right snapshot.

For the current graph and runtime, see [Mixer Target (`targets[].mix`)](configuration/source.md#mixer-target-targetsmix).
Intermediate Mixer-to-Target wires belong to the [previous format](configuration/source.md#mixer-canvas-wiring), not
this checkout.

The view and state are in `frontend/src/app/components/mixer_checkout/`. `CatalogMatches` builds a shared index
into each saved catalog only when the query or catalog changes. `catalog_rows.rs` mounts the visible window and a
small overscan, keeping an exact focused or pending row mounted for keyboard navigation. Its row height drives both
CSS and offsets. `input_catalogs.rs` owns counts, compare search and horizontal source navigation. The draft model is
`frontend/src/model/mixer_checkout.rs`. Run `bin/test.sh --locked -p frontend --lib source_editor` and
`bin/test.sh --locked -p frontend --lib mixer` for native graph, checkout, and routing tests.

---

## 3. Building from Source & Cross-Compilation

If you need to run Tuliprox on specific hardware (e.g., Raspberry Pi) or want a fully static Linux binary without
`glibc` dependencies, follow these steps.

### Static Binary Builds (Linux MUSL)

For a portable Linux binary, the `musl` target is recommended. You can either use the `cross` toolchain (easiest) or
manually install the prerequisites.

#### Option A: Using `cross` (Recommended)

```bash
cargo install cross
cross build -p tuliprox --release --target x86_64-unknown-linux-musl
```

#### Option B: Manual compilation on Debian/Ubuntu

```bash
rustup update
sudo apt-get install pkg-config musl-tools libssl-dev
rustup target add x86_64-unknown-linux-musl

cargo build -p tuliprox --target x86_64-unknown-linux-musl --release
```

### Cross-Compilation (ARM / Windows)

To compile for architectures other than your host, use the `cross` tool or native mingw packages.

**For Raspberry Pi (ARMv7 via Cross):**

```bash
cargo install cross
env RUSTFLAGS="--remap-path-prefix $HOME=~" cross build -p tuliprox --release --target armv7-unknown-linux-musleabihf
```

**For Windows (via Linux Cross-Compiler):**

If you want to compile this project on Linux for Windows, install the `mingw` packages and the target toolchain:

```bash
sudo apt-get install gcc-mingw-w64
rustup target add x86_64-pc-windows-gnu
rustup toolchain install stable-x86_64-pc-windows-gnu

cargo build -p tuliprox --release --target x86_64-pc-windows-gnu
```

---

## 4. Custom Docker Builds

Tuliprox utilizes an advanced Multi-Stage Docker build to compile the Rust backend, the Yew frontend, and extract static
FFmpeg resources in a
single pipeline.

### Standard Build

To build the complete project and create a standard docker image based on your host architecture, run from the root
directory:

```bash
docker build --rm -f docker/Dockerfile --target alpine-final -t tuliprox-fork:local .
```

### Local Alpine preview without the plugin runtime

For the Mixer, Xtream Codes, authentication, web UI, and Jellyfin, build a local preview from the repository root:

```powershell
docker build -f docker/Dockerfile --target alpine-final --build-arg RUST_TARGET=x86_64-unknown-linux-musl --build-arg WITH_PLUGINS=0 --build-arg CARGO_BUILD_JOBS=2 -t tuliprox-preview:mixer-local --progress plain .
```

`WITH_PLUGINS=0` excludes Wasmtime and Cranelift from the native backend build. The image cannot run external plugins,
including plugin outputs; the web UI still uses WebAssembly in the browser. Omit the argument or set `WITH_PLUGINS=1`
for the default plugin-capable build. CI release builds do not use this switch.

`CARGO_BUILD_JOBS=2` caps jobs per Cargo invocation, not across Docker stages. Omit it to use Cargo's default.
The native Dockerfile uses checksum-verified Trunk and wasm-bindgen CLI binaries on amd64 and arm64 and builds those
versions from source on other architectures. When updating the wasm-bindgen crate, update the CLI pin and both archive
checksums. `bash bin/check-docker-build.sh` checks the backend modes and CLI pin without compiling.

The Windows `target/` directory is not in the Docker build context. Use `docker buildx du` to inspect the builder's own
cache and compare cold and repeat builds; clearing Cargo's host cache does not clear Docker's cache. On Docker Desktop
with the WSL 2 backend, check the WSL memory cap and the free space on the drive hosting Docker's disk image if the build
fails with an out-of-memory or no-space error.

### Multi-Arch & Specific Targets

This setup distinguishes between the **Docker Stage** (image flavor) and the **Rust Compilation Target** (CPU
architecture).
You can strictly target specific environments using the `--target` and `--build-arg` flags:

* **`--target`**: Choose the image base. Use `scratch-final` for a hardened, minimal footprint or `alpine-final` if you
  need a shell for debugging.
* **`--build-arg RUST_TARGET`**: Defines the Instruction Set Architecture (ISA) for the binary.

```bash
# Build for x86_64 Linux (Standard Cloud/Desktop)
docker build --rm -f docker/Dockerfile -t tuliprox \
  --target scratch-final \
  --build-arg RUST_TARGET=x86_64-unknown-linux-musl .

# Build for ARM 64-bit (Apple Silicon / Raspberry Pi 4 & 5)
docker build --rm -f docker/Dockerfile -t tuliprox \
  --target scratch-final \
  --build-arg RUST_TARGET=aarch64-unknown-linux-musl .

# Build for ARMv7 (Raspberry Pi 3 / Older IoT)
docker build --rm -f docker/Dockerfile -t tuliprox \
  --target scratch-final \
  --build-arg RUST_TARGET=armv7-unknown-linux-musleabihf .
```

### GitHub-built Pull Request preview image

`Docker Build and Push` can be manually dispatched with a Git ref and an `image_tag` to build a preview without a local
Rust/Docker build. A preview skips the version bump, Git tag, release upload, branch publishing, and GHCR publication.
It uploads a `linux/amd64` Docker image archive as a GitHub Actions artifact instead.

For example, a preview of pull request 3 at commit `26336b5d` uses:

```text
ref: refactor/debloat-inputs
image_tag: pr-3-26336b5d
```

After the workflow succeeds, download the `tuliprox-preview-<tag>` artifact, load it into Docker Desktop, and run it
with a local configuration:

```bash
docker load --input tuliprox-preview-pr-3-26336b5d.tar
docker run --name tuliprox-pr3 --rm -p 8901:8901 \
  -v /absolute/path/config:/app/config \
  -v /absolute/path/data:/app/data \
  tuliprox-preview:pr-3-26336b5d
```

Open `http://localhost:8901`. Replace the tag with the one supplied to the workflow.

### Running the Custom Image (`docker-compose.yml`)

Use the local fork image tag from the standard build, or change `image:` to match the tag you built. Upstream image
and release artifacts may have a different input scope. The example includes a CLI-based healthcheck.

```yaml
version: '3'
services:
  tuliprox:
    container_name: tuliprox
    image: tuliprox-fork:local
    user: "133:144"
    working_dir: /app
    volumes:
      - /opt/tuliprox/config:/app/config
      - /opt/tuliprox/data:/app/data
      - /opt/tuliprox/backup:/app/backup
      - /opt/tuliprox/downloads:/app/downloads
    environment:
      - TZ=Europe/Paris
    ports:
      - "8901:8901"
    restart: unless-stopped
    healthcheck:
      test: [ "CMD", "/app/tuliprox", "-p", "/app/config", "--healthcheck" ]
      interval: 30s
      timeout: 10s
      retries: 3
      start_period: 10s
```

---

## 5. Bare-Metal Deployments (LXC & System Services)

If you prefer running Tuliprox outside of Docker, for instance in a Proxmox LXC container, you can compile and register
it as a native system service.

### Installing in an Alpine Linux LXC Container

To bootstrap a fresh Alpine environment (e.g., Alpine 3.19), install the necessary build tools, clone the repository,
and compile it:

```bash
apk update
apk add nano git yarn bash cargo perl-local-lib perl-module-build make
cd /opt
git clone YOUR_FORK_REPOSITORY_URL tuliprox

# Build Backend
cd /opt/tuliprox/bin
./build_local.sh
ln -s /opt/tuliprox/target/release/tuliprox /bin/tuliprox

# Build Frontend
cd /opt/tuliprox/frontend
yarn
yarn build

# Create Symlinks and Directories
ln -s /opt/tuliprox/frontend/build /web
ln -s /opt/tuliprox/config /config
mkdir /data
mkdir /backup
```

### Creating an OpenRC Service

To run Tuliprox as a background daemon on Alpine, create the file `/etc/init.d/tuliprox`:

```bash
#!/sbin/openrc-run
name=tuliprox
command="/bin/tuliprox"
command_args="-p /config -s"
command_user="root"
command_background="yes"
output_log="/var/log/tuliprox/tuliprox.log"
error_log="/var/log/tuliprox/tuliprox.log"
supervisor="supervise-daemon"

depend() {
    need net
}

start_pre() {
    checkpath --directory --owner $command_user:$command_user --mode 0775 \
           /run/tuliprox /var/log/tuliprox
}
```

Make the script executable and add it to the default boot runlevel:

```bash
chmod +x /etc/init.d/tuliprox
rc-update add tuliprox default
rc-service tuliprox start
```

---

## 6. Docker Container Templates — Deployment Guide

The Tuliprox repository contains ready-to-use Docker Compose templates for a secure reverse proxy stack with VPN egress
and CrowdSec protection.

**Location:** `docker/container-templates/`
**Software baseline:** Traefik v3.5, a current Rust toolchain, and a current Docker/Compose setup.

### Legend & Port Overview

* **Traefik** (`traefik/`): Reverse proxy and TLS (ACME/DNS), dashboard, dynamic security middlewares, and optional
  CrowdSec bouncer. Internal ports: 80 `web`, 443 `websecure`.
* **Gluetun** (`gluetun/`): VPN egress via WireGuard. Sidecars provide **SOCKS5**, **HTTP**, and **Shadowsocks** proxies
  bound to Gluetun’s network stack. Internal ports: 1080/tcp (HTTP), 1388/tcp+udp (SOCKS5), and 9388/tcp+udp
  (Shadowsocks).
* **CrowdSec** (`crowdsec/`): LAPI and bouncers (Traefik and firewall) protect services from brute-force and L7 attacks.
  LAPI uses 127.0.0.1:8080. AppSec must bind to 0.0.0.0:7422; localhost binding makes AppSec unreachable from Traefik
  and breaks enforcement.
* **Tuliprox** (`tuliprox/`): Example application container with Traefik labels and `expose: 8901` for reverse proxying.
  Internal port: 8901.

### Wiring up the Stack

1. **Networks:** Create external Docker networks first:

   ```bash
   docker network create proxy-net
   docker network create crowdsec-net
   ```

2. **Gluetun (VPN & Proxy Sidecar):**

   Provide your Wireguard details in `gluetun/.env.wg` and set a user/pass in `gluetun/.env.socks5-proxy`. Once started (
   `docker-compose up -d`), it
   securely routes all traffic attached to its network through the VPN.

3. **Tuliprox Integration:**

   In your Tuliprox `config.yml`, point the outgoing proxy to the SOCKS5 sidecar:

   ```yaml
   proxy:
     url: socks5://gluetun:1388
     username: "<socks5-proxy-user>"
     password: "<socks5-proxy-password>"
   ```

   Ensure Tuliprox is in the `proxy-net` network to reach the sidecar. All Provider-API, TMDB, and Stream-Proxy traffic
   will now strictly egress
   through the WireGuard tunnel!
