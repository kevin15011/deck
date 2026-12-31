"""Shared release authentication and serialized Linux publication guard."""
import importlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time
import uuid

sys.dont_write_bytecode = True
manifest = importlib.import_module("release-manifest")
REPO = manifest.REPOSITORY
LINUX, DARWIN = manifest.TARGETS
GITHUB = f"https://github.com/{REPO}"


def run(*args, capture=False, **kwargs):
    return subprocess.run(args, check=True, text=True,
                          stdout=subprocess.PIPE if capture else None, **kwargs).stdout


def api(endpoint, *options):
    return json.loads(run("gh", "api", f"repos/{REPO}/{endpoint}", *options, capture=True))


def tag_commit(tag):
    ref = f"refs/tags/{tag}"
    peeled = ref + "^{}"
    lines = run("git", "ls-remote", GITHUB, ref, peeled, capture=True).splitlines()
    refs = {name: sha for sha, name in (line.split() for line in lines)}
    return refs.get(peeled, refs.get(ref))


def trusted_key():
    source = Path("crates/host/src/updater/service.rs").read_text()
    key = re.search(r'const OFFICIAL_PUBLIC_KEY: &str =\s*"([0-9a-f]{64})";', source)
    if not key or os.environ.get("DECK_UPDATE_PUBLIC_KEY", key[1]).lower() != key[1]:
        raise ValueError("Expected the reviewed official update public key.")
    return key[1]


def names(tag, target):
    metadata = f"deck-update-{target}.json"
    return manifest.binary_name(tag, target), metadata, metadata + ".sig"


def download(asset, dest):
    limit = {".txt": 1024, ".sig": 64, ".json": 16384}.get(dest.suffix, manifest.BINARY_LIMIT)
    if not 0 < asset["size"] <= limit:
        raise ValueError(f"Invalid size for {dest.name}")
    with dest.open("wb") as output:
        subprocess.run(["gh", "api", f"repos/{REPO}/releases/assets/{asset['id']}",
                        "-H", "Accept: application/octet-stream"], stdout=output, check=True)
    if dest.stat().st_size != asset["size"]:
        raise ValueError(f"Incomplete download of {dest.name}")


def verify_target(directory, tag, target, key, rows, native_commit=None):
    binary, metadata, signature = names(tag, target)
    path = directory / metadata
    public = directory / "publisher.der"
    public.write_bytes(manifest.ED25519_SPKI_PREFIX + bytes.fromhex(key))
    subprocess.run(["openssl", "pkeyutl", "-verify", "-rawin", "-pubin",
                    "-keyform", "DER", "-inkey", public, "-in", path,
                    "-sigfile", directory / signature], check=True, stdout=subprocess.DEVNULL)
    data = json.loads(path.read_bytes())
    digest = manifest.binary_sha256(directory / binary)
    if (data["version"] != tag[1:] or data["target"] != target or data["channel"] != "stable"
            or data["url"] != f"{GITHUB}/releases/download/{tag}/{binary}"
            or not uuid.UUID(data["build_id"]).int or not 0 < data["published_at"] <= time.time()+300
            or data["min_compatible_schema"] != manifest.MIN_COMPATIBLE_SCHEMA
            or data["sha256"] != digest or rows.get(binary, "").lower() != digest):
        raise ValueError(f"Invalid signed release or checksums for {target}.")
    if native_commit:
        # The stable manifest does not carry a git SHA. Probe only authenticated native bytes.
        executable = (directory / binary).resolve()
        executable.chmod(0o700)
        info = json.loads(run(executable, "build-info", capture=True, timeout=30,
                              env={"PATH":os.environ["PATH"], "DECK_UPDATE_DISABLED":"1"}))
        if info["git_sha"] != native_commit or any(
                info[field] != data[field] for field in ("version", "target", "build_id")):
            raise ValueError("Signed binary does not match the tag commit or manifest.")


def assets_for(release, tag):
    assets = {a["name"]: a for a in release["assets"]}
    if (release["tag_name"] != tag or release["draft"] or release["prerelease"]
            or len(assets) != len(release["assets"])
            or not {"checksums.txt", *names(tag, LINUX)} <= assets.keys()):
        raise ValueError("Expected a published stable release with complete Linux assets.")
    return assets


def verify_remote(release, tag, commit, native, directory):
    assets = assets_for(release, tag)
    darwin = set(names(tag, DARWIN))
    if darwin.intersection(assets) and not darwin <= assets.keys():
        raise ValueError("Partial Darwin publication. Inspect and recover before retrying.")
    complete = darwin <= assets.keys()
    download(assets["checksums.txt"], directory / "checksums.txt")
    rows = manifest.read_checksums(tag, directory)
    if len(rows) != 1 + complete:
        raise ValueError("Incomplete or conflicting checksums.")
    key = trusted_key()
    for target in ([LINUX, DARWIN] if complete else [LINUX]):
        for name in names(tag, target):
            download(assets[name], directory / name)
        verify_target(directory, tag, target, key, rows, commit if target == native else None)
    return complete


def publish_linux(tag, commit, create_tag):
    manifest.validate_tag(tag)
    pages = api("releases?per_page=100", "--paginate", "--slurp")
    current = tag_commit(tag)
    if current != commit and (current or not create_tag):
        raise ValueError("Missing or conflicting release tag.")
    latest = "--latest"
    for page in pages:
        for release in page:
            other = release["tag_name"]
            if other == tag:
                if current != commit:
                    raise ValueError("Existing release has no matching tag.")
                with tempfile.TemporaryDirectory() as directory:
                    verify_remote(release, tag, commit, LINUX, Path(directory))
                print("Verified existing publication. Nothing to upload.")
                return
            if release["draft"] or release["prerelease"]:
                continue
            try:
                manifest.validate_tag(other)
            except ValueError:
                continue
            if tuple(map(int, other[1:].split("."))) > tuple(map(int, tag[1:].split("."))):
                latest = "--latest=false"
    assets = Path("release-assets")
    flags = ["--verify-tag"] if current else ["--target", commit]
    run("gh", "release", "create", tag, "--repo", REPO,
        *(assets / n for n in (*names(tag, LINUX), "checksums.txt")),
        *flags, "--title", f"Deck {tag}", "--generate-notes", latest)


if __name__ == "__main__":
    publish_linux(os.environ["RELEASE_TAG"], run("git", "rev-parse", "HEAD", capture=True).strip(),
                  os.environ["CREATE_TAG"] == "true")
