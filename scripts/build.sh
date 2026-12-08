#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/env.sh
[[ "$(bun --version)" == "1.4.0" ]] || { echo 'Build requires Bun 1.4.0' >&2; exit 1; }
bun install --frozen-lockfile --omit optional
bun run typecheck
bun run build
if [[ "$(uname -s)" == Linux && "$(uname -m)" == x86_64 ]]; then
  if command -v cmake >/dev/null; then
    export DECK_BUNDLED_WHISPER_DIR="$PWD/.tools/whisper"
    bash scripts/build-dictation-engine.sh "$DECK_BUNDLED_WHISPER_DIR"
  else
    echo 'cmake not found: building without bundled Whisper (dictation uses an external whisper-cli)' >&2
  fi
fi
cargo build --locked -p deck2 --release --bin deck
target/release/deck build-info >/dev/null
candidate=$(mktemp dist/.deck.XXXXXX)
trap 'rm -f -- "$candidate"' EXIT
cp -p target/release/deck "$candidate"
mv -fT -- "$candidate" dist/deck
