# Releasing Deck 2

Deck 2 releases are published to `kevin15011/deck` from stable `v2.*` tags on `main`. The first release targets GNU/Linux x86-64 and builds on Ubuntu 22.04. The host requires Linux interfaces such as `/proc`, `prctl`, and Linux system calls for process and filesystem isolation. Deck 1’s macOS and Linux ARM64 packages use a different build pipeline.

## Configure the signing key once

From the repository root, run this with OpenSSL 3, Python 3.11 or newer, and a GitHub CLI account that can manage Actions settings in `kevin15011/deck`.

```bash
bash -ec 'umask 077; set -C; key="$HOME/.config/deck-release/ed25519.pem"; mkdir -p "${key%/*}"; openssl genpkey -algorithm ED25519 > "$key"; publisher=$(python3 scripts/release-manifest.py public-key "$key"); gh secret set DECK_RELEASE_SIGNING_KEY --repo kevin15011/deck < "$key"; gh variable set DECK_UPDATE_PUBLIC_KEY --repo kevin15011/deck --body "$publisher"'
```

Keep a secure backup of the private PEM. If a GitHub settings command fails, retry the following commands with that PEM.

```bash
key="$HOME/.config/deck-release/ed25519.pem"
gh secret set DECK_RELEASE_SIGNING_KEY --repo kevin15011/deck < "$key"
gh variable set DECK_UPDATE_PUBLIC_KEY --repo kevin15011/deck \
  --body "$(python3 scripts/release-manifest.py public-key "$key")"
```

The release build embeds the 64-character hexadecimal public key from the Actions variable. The signer verifies that the private key matches the public key used for compilation. Builds without a publisher key leave the updater disabled. For local tests, `DECK_UPDATE_FEED_URL` and `DECK_UPDATE_PUBLIC_KEY` can override the embedded settings at runtime.

## Publish v2.0.0

After the release changes land on `main` and CI passes, tag the verified commit. The tag version must match `crates/host/Cargo.toml`.

```bash
git fetch origin main
git tag -a v2.0.0 origin/main -m "Deck 2.0.0"
git push origin v2.0.0
```

The tag workflow runs CI, builds and probes the native binary, signs the manifest, and uploads four assets before publishing the release.

| Asset | Contents |
| --- | --- |
| `deck_v2.0.0_linux-x64` | Raw `deck` executable |
| `checksums.txt` | SHA-256 of the executable in `sha256sum` format |
| `deck-update-x86_64-unknown-linux-gnu.json` | Signed update metadata with the build ID and version-pinned download URL |
| `deck-update-x86_64-unknown-linux-gnu.json.sig` | Raw 64-byte Ed25519 signature over the exact JSON bytes |

The updater resolves the manifest from GitHub’s latest release. The manifest declares the earliest compatible state schema. Review that floor in `scripts/release-manifest.py` when releasing a breaking state migration.

## Install

Run from a checkout or download `scripts/install.sh` from the tagged source. A version argument pins the download. The default is the latest stable Deck 2 release.

```bash
bash scripts/install.sh
DECK_INSTALL_DIR="$HOME/bin" bash scripts/install.sh v2.0.0
```

The installer obtains the binary and its checksum from the same release over HTTPS, then atomically replaces the executable in `DECK_INSTALL_DIR` or `~/.local/bin`.
