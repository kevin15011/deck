#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/env.sh
case "$(uname -s)/$(uname -m)" in
  Linux/x86_64|Darwin/arm64) ;;
  *) echo 'Build requires GNU/Linux x86-64 or macOS Apple Silicon.' >&2; exit 1 ;;
esac
[[ "$(bun --version)" == "1.4.0" ]] || { echo 'Build requires Bun 1.4.0' >&2; exit 1; }
bun install --frozen-lockfile --omit optional
bun run typecheck
bun run build
if command -v cmake >/dev/null; then
  export DECK_BUNDLED_WHISPER_DIR="$PWD/.tools/whisper"
  bash scripts/build-dictation-engine.sh "$DECK_BUNDLED_WHISPER_DIR"
else
  echo 'cmake not found: building without bundled Whisper (dictation uses an external whisper-cli)' >&2
fi
cargo build --locked -p deck2 --release --bin deck
staging=$(mktemp -d dist/.deck-build.XXXXXX)
trap 'rm -rf -- "$staging"' EXIT
cp -p target/release/deck "$staging/deck2"
"$staging/deck2" build-info >/dev/null
# Existing browser smoke scripts launch dist/deck.
ln -s deck2 "$staging/deck"
mv -f -- "$staging/deck2" dist/
mv -f -- "$staging/deck" dist/
