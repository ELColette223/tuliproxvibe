#!/usr/bin/env bash
# Verify both local Docker backend modes without compiling the workspace.
set -euo pipefail
cd "$(dirname "$0")/.."

fail() { printf 'check-docker-build: %s\n' "$*" >&2; exit 1; }

work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
cat > "$work/cargo" <<'EOF'
#!/usr/bin/env sh
printf '%s\n' "$@"
EOF
chmod +x "$work/cargo"

target=x86_64-unknown-linux-musl
build() {
    PATH="$work:$PATH" RUST_TARGET="$target" WITH_PLUGINS="$1" sh bin/build_docker_backend.sh
}

expected=$(printf '%s\n' build --locked -p tuliprox --bin tuliprox --target "$target" --release)
[[ $(build 1) == "$expected" ]] || fail 'the default build must build only tuliprox with its default features'
[[ $(build 0) == "$expected"$'\n--no-default-features' ]] || fail 'the preview must build only tuliprox without its default features'
for invalid in '' typo; do
    if build "$invalid" >/dev/null 2>&1; then
        fail "invalid WITH_PLUGINS='$invalid' must fail"
    fi
done

grep -qx 'ARG WITH_PLUGINS=1' docker/Dockerfile || fail 'the Docker image must default to a plugin-capable backend'
grep -qF 'COPY bin/build_docker_backend.sh /usr/local/bin/build-docker-backend' docker/Dockerfile ||
    fail 'the Dockerfile must ship the backend build script into its builder'

# Check the graph rather than Cargo.lock: unused optional packages stay locked.
graph() { cargo tree --locked -p tuliprox --target "$target" -e normal,build --prefix none --format '{p}' "$@"; }
full=$(graph)
slim=$(graph --no-default-features)
for name in tuliprox-plugins wasmtime; do
    grep -q "^$name " <<< "$full" || fail "the default build lost $name"
done
if grep -Eq '^(tuliprox-plugins|wasmtime|cranelift-codegen) ' <<< "$slim"; then
    fail 'the preview still includes the Wasmtime/Cranelift runtime'
fi
for name in tuliprox-auth tuliprox-iptv tuliprox-media-server tuliprox-processing; do
    grep -q "^$name " <<< "$slim" || fail "the preview lost $name"
done

# The pinned frontend CLI should match the version of the crate being compiled.
cli=$(sed -n 's/^ARG WASM_BINDGEN_CLI_VERSION=//p' docker/Dockerfile)
crate=$(awk '/^name = "wasm-bindgen"$/ { getline; gsub(/"/, "", $3); print $3; exit }' Cargo.lock)
[[ -n $cli && $cli == "$crate" ]] || fail "Docker pins wasm-bindgen CLI '$cli' but Cargo.lock pins '$crate'"

echo 'check-docker-build: both backend modes and the wasm-bindgen version match'
