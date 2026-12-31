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
    printf 'Installs the latest compatible stable Deck 2 release by default. Set DECK_INSTALL_DIR to change the destination.\n'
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
            continue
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
    [[ -n "$requested_version" ]] || fail "Expected a nonempty version."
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

install_dir=${DECK_INSTALL_DIR:-"$HOME/.local/bin"}
mkdir -p -- "$install_dir"
destination="$install_dir/deck"
[[ ! -L "$destination" && ( ! -e "$destination" || -f "$destination" ) ]] ||
    fail "Refusing to replace $destination because it is not a regular file."

staging=$(mktemp -d -- "$install_dir/.deck-install.XXXXXX")
trap 'rm -rf -- "$staging"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
read_checksum() {
    asset="deck_${tag}_${catalog_key}"
    url="$release_root/download/$tag"
    fetch --output "$staging/checksums.txt" "$url/checksums.txt"
    expected=$(LC_ALL=C awk -v prefix="deck_${tag}_" -v name="$asset" '
        {
            digest = substr($0, 1, 64)
            file = substr($0, 67)
            if (length(digest) != 64 || digest ~ /[^0-9a-fA-F]/ ||
                substr($0, 65, 2) != "  " || seen[file]++ ||
                (file != prefix "linux-x64" && file != prefix "darwin-arm64")) exit 1
            if (file == name) result = tolower(digest)
        }
        END { if (!NR) exit 1; print result }' "$staging/checksums.txt") ||
        fail "Malformed or duplicate SHA-256 checksum in $tag."
}

discover_mac() {
    python3 -I -c '' >/dev/null 2>&1 || fail 'Install Python 3 or pass --version v2.x.y for a known macOS release.'
    local page best='' more result
    for page in 1 2 3; do
        fetch --max-time 15 --max-filesize 8388608 -H 'Accept: application/vnd.github+json' \
            -A Deck-Updater --output "$staging/releases" \
            "https://api.github.com/repos/kevin15011/deck/releases?per_page=100&page=$page" ||
            fail 'GitHub release lookup failed. Retry later or pin a known macOS version.'
        result=$(python3 -I - "$staging/releases" "$best" <<'PY'
import json, re, sys

def invalid(value):
    raise ValueError("Invalid GitHub release response")

def unique_fields(pairs):
    fields = dict(pairs)
    if len(fields) != len(pairs):
        invalid(None)
    return fields

def version(tag):
    return tuple(map(int, tag[1:].split(".")))

with open(sys.argv[1], encoding="utf-8") as stream:
    releases = json.load(stream, parse_constant=invalid, object_pairs_hook=unique_fields)
if not isinstance(releases, list) or len(releases) > 100:
    invalid(None)
best = sys.argv[2]
manifest = "deck-update-aarch64-apple-darwin.json"
for release in releases:
    tag = release["tag_name"]
    if type(release["draft"]) is not bool or type(release["prerelease"]) is not bool:
        invalid(None)
    if release["draft"] or release["prerelease"] or not re.fullmatch(r"v2(\.(0|[1-9][0-9]*)){2}", tag):
        continue
    if not isinstance(release["assets"], list):
        invalid(None)
    required = {f"deck_{tag}_darwin-arm64", manifest, manifest+".sig", "checksums.txt"}
    if required <= {a["name"] for a in release["assets"]} and (not best or version(tag) > version(best)):
        best = tag
print(len(releases), best)
PY
        ) || fail 'Invalid GitHub releases response.'
        read -r more best <<< "$result"
        [[ "$more" == 100 ]] || break
    done
    [[ "$best" =~ $tag_pattern ]] || fail 'No complete macOS release found in the first 300 releases.'
    tag=$best
}

read_checksum
if [[ -z "$expected" && -z "$requested_version" && "$catalog_key" == darwin-arm64 ]]; then
    discover_mac
    read_checksum
fi
[[ -n "$expected" ]] || fail "$tag does not include a $catalog_key build. Choose a published version with --version."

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
