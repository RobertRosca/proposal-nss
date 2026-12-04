#!/bin/bash
# nextest run-wrapper for the nss binary in the ci profile: the container is already isolated, so
# only put the fresh debug build of the module first on the library path, while the daemons keep
# the installed release module.
set -euo pipefail
so=$(realpath -e "$(dirname "$0")/../../target/debug/libnss_proposal.so") # build-module in .config/nextest.toml
t=$(mktemp -d); trap 'rm -rf "$t"' EXIT
ln -s "$so" "$t/libnss_proposal.so.2"
LD_LIBRARY_PATH="$t" "$@"
