#!/usr/bin/env bash
# Run the integration tests against a throwaway container: tests/containers/run.sh debian:12
set -euo pipefail
base=${1:?Usage: $0 <base image>, for example debian:12}
here=$(cd "$(dirname "$0")" && pwd)
engine=${ENGINE:-$(command -v docker || command -v podman)} || { echo "Install Docker or Podman first" >&2; exit 1; }
work=$(mktemp -d)
container=
cleanup() {
  if [ -n "$container" ]; then "$engine" rm -f "$container" >/dev/null || true; fi
  rm -rf "$work"
}
trap cleanup EXIT

ssh-keygen -q -t ed25519 -N '' -f "$work/key"
cp "$here/Dockerfile" "$work/"
"$engine" build -q --build-arg "BASE=$base" -t bakussh-test "$work" >/dev/null
container=$("$engine" run -d -p 127.0.0.1::22 bakussh-test)
address=$("$engine" port "$container" 22/tcp | head -n 1)

export BAKUSSH_TEST_HOST=127.0.0.1 BAKUSSH_TEST_PORT=${address##*:} BAKUSSH_TEST_USER=tester BAKUSSH_TEST_KEY=$work/key
for _ in $(seq 50); do
  ssh-keyscan -p "$BAKUSSH_TEST_PORT" 127.0.0.1 >/dev/null 2>&1 && break
  sleep 0.2
done
cd "$here/../../src-tauri"
cargo test --locked --test ssh --test files --test terminal --test ops || { "$engine" logs --tail 50 "$container"; exit 1; }
