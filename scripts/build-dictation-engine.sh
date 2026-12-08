#!/usr/bin/env bash
set -euo pipefail

output=$(mkdir -p "$1" && cd "$1" && pwd)
commit=d1be6fde11ac6e0407606b4e42fe72d34add8037
checksum=645445da884df6dbd52b30f82d7be7c01d1767c938714e477e786b88d529e9f4
# Reuse a previous build of the same pinned source instead of recompiling every build.
stamp="$output/whisper-source.sha256"
if [[ -s "$output/whisper-cli-portable" && -s "$output/whisper-cli-avx2" && -s "$output/whisper-license" ]] \
  && [[ "$(cat "$stamp" 2>/dev/null)" == "$commit $checksum" ]]; then
  exit 0
fi
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT

curl --fail --silent --show-error --location --proto '=https' --retry 3 \
  "https://codeload.github.com/ggml-org/whisper.cpp/tar.gz/$commit" -o "$work/source.tar.gz"
printf '%s  %s\n' "$checksum" "$work/source.tar.gz" | sha256sum --check
mkdir "$work/source"
tar -xzf "$work/source.tar.gz" --strip-components=1 -C "$work/source"

# Keep a portable x86-64 build and one accelerated build selected by the host.
for variant in portable avx2; do
  accelerated=OFF
  [[ "$variant" != avx2 ]] || accelerated=ON
  cmake -S "$work/source" -B "$work/$variant" \
    -DCMAKE_BUILD_TYPE=Release -DWHISPER_BUILD_IS_DEV=OFF -DBUILD_SHARED_LIBS=OFF \
    -DWHISPER_BUILD_TESTS=OFF -DWHISPER_BUILD_SERVER=OFF \
    -DGGML_NATIVE=OFF -DGGML_OPENMP=OFF -DGGML_CCACHE=OFF \
    -DGGML_SSE42="$accelerated" -DGGML_AVX="$accelerated" -DGGML_AVX2="$accelerated" \
    -DGGML_BMI2="$accelerated" -DGGML_FMA="$accelerated" -DGGML_F16C="$accelerated" \
    '-DCMAKE_EXE_LINKER_FLAGS=-static-libstdc++ -static-libgcc'
  cmake --build "$work/$variant" --target whisper-cli --parallel "${DECK_WHISPER_BUILD_JOBS:-2}"
  install -m 0755 "$work/$variant/bin/whisper-cli" "$output/whisper-cli-$variant"
done
install -m 0644 "$work/source/LICENSE" "$output/whisper-license"
printf '%s %s\n' "$commit" "$checksum" > "$stamp"
