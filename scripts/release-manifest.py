#!/usr/bin/env python3
"""Produce the signed Deck 2 release metadata using Python 3 and OpenSSL 3."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import time
import uuid


REPOSITORY = "kevin15011/deck"
TARGET = "x86_64-unknown-linux-gnu"
# State schema of the first public Deck 2 release. Raise for a breaking change.
MIN_COMPATIBLE_SCHEMA = 18
BINARY_LIMIT = 512 * 1024 * 1024
ED25519_SPKI_PREFIX = bytes.fromhex("302a300506032b6570032100")


def openssl(args, key):
    return subprocess.run(
        ["openssl", *args], input=key, stdout=subprocess.PIPE, check=True
    ).stdout


def public_key(key):
    der = openssl(["pkey", "-pubout", "-outform", "DER"], key)
    if not der.startswith(ED25519_SPKI_PREFIX) or len(der) != len(ED25519_SPKI_PREFIX) + 32:
        raise ValueError("The signing key must be an Ed25519 private key.")
    return der[len(ED25519_SPKI_PREFIX):].hex()


def package(tag, commit, build_info, assets):
    if not re.fullmatch(r"v2\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)", tag):
        raise ValueError("Use a stable Deck 2 tag such as v2.0.0.")
    key = os.environ.pop("DECK_RELEASE_SIGNING_KEY", "").encode()
    if not key:
        raise ValueError("Set the DECK_RELEASE_SIGNING_KEY secret to the Ed25519 private PEM.")
    if public_key(key) != os.environ.get("DECK_UPDATE_PUBLIC_KEY", "").lower():
        raise ValueError("DECK_UPDATE_PUBLIC_KEY does not match the release signing key.")

    version = tag[1:]
    build = json.loads(build_info.read_text(encoding="utf-8"))
    if (build["version"], build["target"], build["git_sha"]) != (version, TARGET, commit):
        raise ValueError("The binary version, target or commit does not match this release.")
    build_id = uuid.UUID(build["build_id"])
    if not build_id.int:
        raise ValueError("The release build ID must be nonzero.")

    name = f"deck_{tag}_linux-x64"
    binary = assets / name
    if not 0 < binary.stat().st_size <= BINARY_LIMIT:
        raise ValueError("The release binary is empty or exceeds the updater's size limit.")
    with binary.open("rb") as candidate:
        sha256 = hashlib.file_digest(candidate, "sha256").hexdigest()
    manifest = {
        "version": version,
        "build_id": str(build_id),
        "channel": "stable",
        "target": TARGET,
        "sha256": sha256,
        "url": f"https://github.com/{REPOSITORY}/releases/download/{tag}/{name}",
        "min_compatible_schema": MIN_COMPATIBLE_SCHEMA,
        "published_at": int(time.time()),
    }
    path = assets / f"deck-update-{TARGET}.json"
    path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    signature = openssl(
        ["pkeyutl", "-sign", "-rawin", "-inkey", "/dev/stdin", "-in", str(path)], key
    )
    if len(signature) != 64:
        raise ValueError("Expected a 64-byte Ed25519 signature.")
    path.with_suffix(".json.sig").write_bytes(signature)
    (assets / "checksums.txt").write_text(f"{sha256}  {name}\n", encoding="utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    key_command = commands.add_parser("public-key", help="Print the updater key for a private PEM.")
    key_command.add_argument("private_pem", type=Path)
    release = commands.add_parser("package", help="Sign the release metadata and write checksums.")
    release.add_argument("tag")
    release.add_argument("commit")
    release.add_argument("build_info", type=Path)
    release.add_argument("assets", type=Path)
    args = parser.parse_args()
    try:
        if args.command == "public-key":
            print(public_key(args.private_pem.read_bytes()))
        else:
            package(args.tag, args.commit, args.build_info, args.assets)
    except (ValueError, OSError, KeyError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"release-manifest: {error}\n")


if __name__ == "__main__":
    main()
