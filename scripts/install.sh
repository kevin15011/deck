#!/usr/bin/env bash
set -euo pipefail

release_root=https://github.com/kevin15011/deck/releases
tag_pattern='^v2\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$'

fail() {
    printf 'deck install: %s\n' "$*" >&2
    exit 1
}

usage() {
    printf 'Usage: %s [--no-autostart] [--version v2.MINOR.PATCH | v2.MINOR.PATCH]\n' "${0##*/}"
    printf 'Installs the latest stable Deck 2 release by default. Set DECK_INSTALL_DIR to change the destination.\n'
    printf 'Use --no-autostart to disable login startup. Existing manual installs require deck autostart enable.\n'
}

requested_version=''
autostart=''
while (( $# > 0 )); do
    case "$1" in
        --help|-h)
            usage
            exit 0
            ;;
        --no-autostart)
            autostart=--no-autostart
            shift
            ;;
        --version)
            (( $# >= 2 )) || fail 'Expected a version after --version.'
            [[ -z "$requested_version" ]] || fail 'Expected at most one version argument.'
            requested_version=$2
            shift 2
            ;;
        --version=*)
            [[ -z "$requested_version" ]] || fail 'Expected at most one version argument.'
            requested_version=${1#--version=}
            shift
            ;;
        -*)
            fail "Unknown option: $1"
            ;;
        *)
            [[ -z "$requested_version" ]] || fail 'Expected at most one version argument.'
            requested_version=$1
            shift
            ;;
    esac
done
os=$(uname -s)
arch=$(uname -m)
case "$os/$arch" in
    Linux/x86_64) catalog_key=linux-x64 ;;
    Darwin/arm64) catalog_key=darwin-arm64 ;;
    *) fail "Unsupported platform $os/$arch. Deck 2 supports GNU/Linux x86-64 and macOS Apple Silicon." ;;
esac

if command -v sha256sum >/dev/null; then
    hash_command=(sha256sum)
elif command -v shasum >/dev/null; then
    hash_command=(shasum -a 256)
else
    fail 'Install requires sha256sum or shasum to verify the download.'
fi

fetch() {
    curl --disable --fail --silent --show-error --location --proto '=https' --proto-redir '=https' "$@"
}

if [[ -n "$requested_version" ]]; then
    tag="v${requested_version#v}"
else
    latest=$(fetch --output /dev/null --write-out '%{url_effective}' "$release_root/latest")
    [[ "$latest" == "$release_root/tag/"* ]] || fail 'Could not resolve the latest release tag.'
    tag=${latest#"$release_root/tag/"}
fi
[[ "$tag" =~ $tag_pattern ]] || fail 'Expected a stable Deck 2 release tag such as v2.0.0.'

asset="deck_${tag}_${catalog_key}"
url="$release_root/download/$tag"
install_dir=${DECK_INSTALL_DIR:-"$HOME/.local/bin"}
mkdir -p -- "$install_dir"
destination="$install_dir/deck"
[[ ! -L "$destination" && ( ! -e "$destination" || -f "$destination" ) ]] ||
    fail "Refusing to replace $destination because it is not a regular file."

staging=$(mktemp -d -- "$install_dir/.deck-install.XXXXXX")
trap 'rm -rf -- "$staging"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
fetch --output "$staging/checksums.txt" "$url/checksums.txt"
expected=$(awk -v name="$asset" '$2 == name { digest = $1; matches++ }
    END { if (matches == 1) print digest; else exit 1 }' "$staging/checksums.txt") ||
    fail "Expected exactly one SHA-256 checksum for $asset."
[[ "$expected" =~ ^[a-f0-9]{64}$ ]] || fail "Invalid SHA-256 checksum for $asset."

fetch --output "$staging/deck" "$url/$asset"
actual=$("${hash_command[@]}" < "$staging/deck")
[[ "${actual%% *}" == "$expected" ]] || fail 'SHA-256 checksum mismatch.'
chmod -- 0755 "$staging/deck"
# Only execute the verified payload. Compatible releases share the updater's
# installation lock and reconcile login settings after the atomic rename.
if protocol=$("$staging/deck" managed-protocol </dev/null 2>/dev/null); then
    [[ "$protocol" == deck-managed-v2 ]] || fail 'Unsupported lifecycle protocol. Update the installer.'
    "$staging/deck" install-verified ${autostart:+"$autostart"} </dev/null
else
    # Older pinned versions have no lifecycle protocol. Never bypass an
    # existing managed installation or downgrade across an activation.
    [[ ! -e "$install_dir/.deck-update.lock" && ! -L "$install_dir/.deck-update.lock" &&
       ! -e "$install_dir/.deck-activation.json" && ! -L "$install_dir/.deck-activation.json" ]] ||
        fail 'Cannot install a legacy build over a lifecycle-aware installation.'
    mv -f -- "$staging/deck" "$install_dir/"
fi
printf 'Installed Deck %s at %s\n' "${tag#v}" "$destination"
