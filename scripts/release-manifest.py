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
TARGETS = {
    "x86_64-unknown-linux-gnu": "linux-x64",
    "aarch64-apple-darwin": "darwin-arm64",
}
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


def validate_tag(tag):
    if not re.fullmatch(r"v2\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)", tag):
        raise ValueError("Use a stable Deck 2 tag such as v2.0.0.")


def binary_name(tag, target):
    return f"deck_{tag}_{TARGETS[target]}"


def binary_sha256(binary):
    if not 0 < binary.stat().st_size <= BINARY_LIMIT:
        raise ValueError("The release binary is empty or exceeds the updater's size limit.")
    with binary.open("rb") as candidate:
        return hashlib.file_digest(candidate, "sha256").hexdigest()


def package(tag, commit, build_info, assets, target, *, key=None, expected_key=None):
    validate_tag(tag)
    if key is None:
        key = os.environ.pop("DECK_RELEASE_SIGNING_KEY", "").encode()
    if expected_key is None:
        expected_key = os.environ.get("DECK_UPDATE_PUBLIC_KEY", "")
    if not key:
        raise ValueError("Set the DECK_RELEASE_SIGNING_KEY secret to the Ed25519 private PEM.")
    if public_key(key) != expected_key.lower():
        raise ValueError("DECK_UPDATE_PUBLIC_KEY does not match the release signing key.")

    version = tag[1:]
    build = json.loads(build_info.read_text(encoding="utf-8"))
    if (build["version"], build["target"], build["git_sha"]) != (version, target, commit):
        raise ValueError("The binary version, target or commit does not match this release.")
    build_id = uuid.UUID(build["build_id"])
    if not build_id.int:
        raise ValueError("The release build ID must be nonzero.")

    name = binary_name(tag, target)
    manifest = {
        "version": version,
        "build_id": str(build_id),
        "channel": "stable",
        "target": target,
        "sha256": binary_sha256(assets / name),
        "url": f"https://github.com/{REPOSITORY}/releases/download/{tag}/{name}",
        "min_compatible_schema": MIN_COMPATIBLE_SCHEMA,
        "published_at": int(time.time()),
    }
    path = assets / f"deck-update-{target}.json"
    path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    signature = openssl(
        ["pkeyutl", "-sign", "-rawin", "-inkey", "/dev/stdin", "-in", str(path)], key
    )
    if len(signature) != 64:
        raise ValueError("Expected a 64-byte Ed25519 signature.")
    path.with_suffix(".json.sig").write_bytes(signature)


def checksums(tag, assets, targets):
    validate_tag(tag)
    lines = []
    for target in targets:
        name = binary_name(tag, target)
        lines.append(f"{binary_sha256(assets / name)}  {name}\n")
    (assets / "checksums.txt").write_text("".join(lines), encoding="utf-8")


def read_checksums(tag, assets):
    validate_tag(tag)
    rows = {}
    allowed = {binary_name(tag, target) for target in TARGETS}
    data = (assets / "checksums.txt").read_bytes().decode("ascii")
    for line in data.removesuffix("\n").split("\n"):
        digest, _, name = line.partition("  ")
        if (not re.fullmatch("[0-9a-fA-F]{64}", digest)
                or name not in allowed or name in rows):
            raise ValueError("Malformed, unexpected or duplicate checksum entry.")
        rows[name] = digest
    return rows


def merge_checksums(tag, assets, target):
    rows = read_checksums(tag, assets)
    name = binary_name(tag, target)
    rows[name] = binary_sha256(assets / name)
    names = [binary_name(tag, t) for t in TARGETS]
    (assets / "checksums.txt").write_text(
        "".join(f"{rows[n]}  {n}\n" for n in names if n in rows), encoding="ascii"
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    key_command = commands.add_parser("public-key", help="Print the updater key for a private PEM.")
    key_command.add_argument("private_pem", type=Path)
    release = commands.add_parser("package", help="Sign a target's release manifest.")
    release.add_argument("--target", required=True, choices=TARGETS)
    release.add_argument("tag")
    release.add_argument("commit")
    release.add_argument("build_info", type=Path)
    release.add_argument("assets", type=Path)
    checksum = commands.add_parser("checksums", help="Write checksums for the release binaries.")
    checksum.add_argument("--target", choices=TARGETS, help="Hash only this target.")
    checksum.add_argument("tag")
    checksum.add_argument("assets", type=Path)
    merge = commands.add_parser("merge-checksums", help="Update one target in checksums.txt.")
    merge.add_argument("--target", required=True, choices=TARGETS)
    merge.add_argument("tag")
    merge.add_argument("assets", type=Path)
    args = parser.parse_args()
    try:
        if args.command == "public-key":
            print(public_key(args.private_pem.read_bytes()))
        elif args.command == "package":
            package(args.tag, args.commit, args.build_info, args.assets, args.target)
        elif args.command == "merge-checksums":
            merge_checksums(args.tag, args.assets, args.target)
        else:
            checksums(args.tag, args.assets, [args.target] if args.target else TARGETS)
    except (ValueError, OSError, KeyError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"release-manifest: {error}\n")


if __name__ == "__main__":
    main()
