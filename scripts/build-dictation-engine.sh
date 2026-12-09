#!/usr/bin/env bash
set -euo pipefail

output=$(mkdir -p "$1" && cd "$1" && pwd)
commit=d1be6fde11ac6e0407606b4e42fe72d34add8037
checksum=645445da884df6dbd52b30f82d7be7c01d1767c938714e477e786b88d529e9f4
# Reuse a previous build of the same pinned source instead of recompiling every build.
stamp="$output/whisper-source.sha256"
case "$(uname -s):$(uname -m)" in
  Linux:x86_64) variants=(portable avx2) ;;
  Darwin:arm64) variants=(metal) ;;
  *) echo "Unsupported dictation build platform" >&2; exit 1 ;;
esac
complete=true
for variant in "${variants[@]}"; do
  [[ -s "$output/whisper-cli-$variant" ]] || complete=false
done
if "$complete" && [[ -s "$output/whisper-license" ]] \
  && [[ "$(cat "$stamp" 2>/dev/null)" == "$commit $checksum" ]]; then
  exit 0
fi
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT

curl --fail --silent --show-error --location --proto '=https' --retry 3 \
  "https://codeload.github.com/ggml-org/whisper.cpp/tar.gz/$commit" -o "$work/source.tar.gz"
if command -v sha256sum >/dev/null; then
  hash_command=(sha256sum)
else
  hash_command=(shasum -a 256)
fi
actual=$("${hash_command[@]}" "$work/source.tar.gz" | awk '{print $1}')
if [[ "$actual" != "$checksum" ]]; then
  echo "Unexpected whisper.cpp checksum: $actual" >&2
  exit 1
fi
mkdir "$work/source"
tar -xzf "$work/source.tar.gz" --strip-components=1 -C "$work/source"

for variant in "${variants[@]}"; do
  if [[ "$variant" == metal ]]; then
    flags=(-DGGML_METAL=ON -DGGML_METAL_EMBED_LIBRARY=ON -DGGML_ACCELERATE=ON)
  else
    accelerated=OFF
    [[ "$variant" != avx2 ]] || accelerated=ON
    flags=(-DGGML_SSE42="$accelerated" -DGGML_AVX="$accelerated" -DGGML_AVX2="$accelerated"
      -DGGML_BMI2="$accelerated" -DGGML_FMA="$accelerated" -DGGML_F16C="$accelerated"
      '-DCMAKE_EXE_LINKER_FLAGS=-static-libstdc++ -static-libgcc')
  fi
  cmake -S "$work/source" -B "$work/$variant" \
    -DCMAKE_BUILD_TYPE=Release -DWHISPER_BUILD_IS_DEV=OFF -DBUILD_SHARED_LIBS=OFF \
    -DWHISPER_BUILD_TESTS=OFF -DWHISPER_BUILD_SERVER=OFF \
    -DGGML_NATIVE=OFF -DGGML_OPENMP=OFF -DGGML_CCACHE=OFF "${flags[@]}"
  cmake --build "$work/$variant" --target whisper-cli --parallel "${DECK_WHISPER_BUILD_JOBS:-2}"
  # Rename a fresh inode so Apple Silicon can use the embedded signature.
  stage=$(mktemp "$output/.whisper-cli-$variant.XXXXXX")
  install -m 0755 "$work/$variant/bin/whisper-cli" "$stage"
  mv -f "$stage" "$output/whisper-cli-$variant"
done
install -m 0644 "$work/source/LICENSE" "$output/whisper-license"
printf '%s %s\n' "$commit" "$checksum" > "$stamp"
