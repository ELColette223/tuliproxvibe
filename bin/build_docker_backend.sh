#!/bin/sh
# Compile only the binary copied into the native Docker images.
set -eu

set -- build --locked -p tuliprox --bin tuliprox --target "${RUST_TARGET:?}" --release
case "${WITH_PLUGINS-1}" in
    1) ;;
    0) set -- "$@" --no-default-features ;;
    *) printf '%s\n' 'WITH_PLUGINS must be 0 or 1' >&2; exit 2 ;;
esac

exec cargo "$@"
