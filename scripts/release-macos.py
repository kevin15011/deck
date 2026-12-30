#!/usr/bin/env python3
"""Verify Deck locally and optionally attach a signed Apple Silicon build."""
import argparse
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tempfile

if sys.version_info < (3, 11):
    sys.exit("release-macos: Python 3.11 or newer is required.")

import tomllib

sys.dont_write_bytecode = True
import release_publication as pub

ROOT = Path(__file__).resolve().parents[1]
TARGET = ROOT / "target"
BINARY = TARGET / pub.DARWIN / "release/deck"
RECOVERY = Path.home() / ".config/deck-release/recovery"


def prerequisites(local_only):
    if platform.system() != "Darwin" or platform.machine() != "arm64":
        raise ValueError("Run natively on an Apple Silicon Mac.")
    for tool in ["git", "bun", "bunx", "node", "cargo", "xcrun", "codesign", "openssl"]:
        if not shutil.which(tool):
            raise ValueError(f"Install {tool} first.")
    pub.run("xcrun", "--find", "clang")
    if not pub.run("openssl", "version", capture=True).startswith("OpenSSL 3."):
        raise ValueError("Put OpenSSL 3 on PATH.")
    if not local_only:
        pub.run("gh", "auth", "status", "--hostname", "github.com")


def verify():
    with tempfile.TemporaryDirectory(prefix="d", dir="/private/tmp") as tmp:
        env = dict(os.environ, TMPDIR=str(Path(tmp).resolve()), RUST_TEST_THREADS="6",
                   DECK_UPDATE_DISABLED="1", PYTHONDONTWRITEBYTECODE="1",
                   CARGO_TARGET_DIR=str(TARGET))
        test = "cargo test --locked -p deck2"
        pub.run(sys.executable, "-m", "unittest", "discover", "-s", "scripts", "-p", "test_*.py", env=env)
        commands = [
            "bun install --frozen-lockfile --omit optional", "bun run typecheck",
            "bunx --no-install playwright install chromium", "bun test frontend/src", "bun run build",
            test + " --lib platform:: -- --nocapture",
            test + " --lib git_review::tests::git_sections_raw_bases_and_nonmutation -- --exact --nocapture",
            test + " --lib quota::native_tests::agy_refresh_persists_five_hour_and_weekly_and_settles_process -- --exact --nocapture",
            test, "node scripts/dictation-compat.cjs target/debug/deck",
            "node scripts/dictation-browser.cjs target/debug/deck",
        ]
        for command in commands:
            pub.run(*command.split(), env=env)


def package_version():
    return tomllib.loads(Path("crates/host/Cargo.toml").read_text())["package"]["version"]


def checkout(tag):
    if pub.run("git", "status", "--porcelain", capture=True).strip():
        raise ValueError("Use a clean checkout. Preserve local work in a separate worktree.")
    remote_ref = f"refs/remotes/origin/deck-release-tags/{tag}"
    pub.run("git", "fetch", "--no-tags", "origin", "refs/heads/main:refs/remotes/origin/main",
            f"+refs/tags/{tag}:{remote_ref}")
    head = pub.run("git", "rev-parse", "HEAD", capture=True).strip()
    remote_tag = pub.run("git", "rev-parse", f"{remote_ref}^{{commit}}", capture=True).strip()
    expected = pub.tag_commit(tag)
    if head != remote_tag or head != expected or package_version() != tag[1:]:
        raise ValueError(
            f"Check out the exact {tag} commit ({expected}); this checkout is at {head} "
            f"with package version {package_version()}."
        )
    pub.run("git", "merge-base", "--is-ancestor", head, "origin/main")
    return head


def signing_key(path):
    if not path.is_file() or path.stat().st_mode & 0o077:
        raise ValueError("Use a private Ed25519 PEM file with mode 0600.")
    pem = path.read_bytes()
    if pub.manifest.public_key(pem) != pub.trusted_key():
        raise ValueError("Signing key differs from the reviewed publisher key.")
    return pem


def stage(tag, commit, pem, assets):
    key = pub.trusted_key()
    pub.run("cargo", "build", "--locked", "-p", "deck2", "--release", "--bin", "deck",
            "--target", pub.DARWIN, env=dict(os.environ, DECK_UPDATE_PUBLIC_KEY=key,
                                             CARGO_TARGET_DIR=str(TARGET)))
    binary = assets / pub.names(tag, pub.DARWIN)[0]
    shutil.copy2(BINARY, binary)
    pub.run("codesign", "--verify", "--strict", binary)
    info = assets / "build-info.json"
    info.write_text(pub.run(binary, "build-info", capture=True))
    pub.manifest.package(tag, commit, info, assets, pub.DARWIN, key=pem, expected_key=key)
    pub.manifest.merge_checksums(tag, assets, pub.DARWIN)
    pub.verify_target(assets, tag, pub.DARWIN, key, pub.manifest.read_checksums(tag, assets))


def snapshot(release, tag):
    if release["immutable"]:
        raise ValueError("Cannot attach assets to an immutable release.")
    assets = pub.assets_for(release, tag)
    return release["id"], {name:(item["id"], item.get("digest")) for name,item in assets.items()}


def revalidate(tag, commit, before, recheck, expected, added=()):
    current = pub.api(f"releases/tags/{tag}")
    release_id, identities = snapshot(current, tag)
    if (release_id != before[0] or pub.tag_commit(tag) != commit
            or identities.keys() != before[1].keys() | set(added)
            or any(identities[name] != identity for name, identity in before[1].items()
                   if name not in added)):
        raise ValueError("Release or assets changed during verification.")
    sums = pub.assets_for(current, tag)["checksums.txt"]
    pub.download(sums, recheck / "checksums.txt")
    if (recheck / "checksums.txt").read_bytes() != expected:
        raise ValueError("Remote checksums changed during verification.")


def publish(tag, commit, assets, before, original):
    if checkout(tag) != commit:
        raise ValueError("Checkout changed during verification.")
    recheck = assets / "recheck"
    recheck.mkdir()
    revalidate(tag, commit, before, recheck, original)
    RECOVERY.mkdir(parents=True, exist_ok=True, mode=0o700)
    backup = Path(tempfile.mkdtemp(dir=RECOVERY, prefix=tag+"-")) / "checksums.txt"
    backup.write_bytes(original)
    print(f"Original checksums saved at {backup}", flush=True)
    binary, metadata, sig = pub.names(tag, pub.DARWIN)
    try:
        for name in (binary, sig, "checksums.txt", metadata):
            if name == "checksums.txt":
                revalidate(tag, commit, before, recheck, original, (binary, sig))
            elif name == metadata:
                revalidate(tag, commit, before, recheck, (assets / "checksums.txt").read_bytes(),
                           (binary, sig, "checksums.txt"))
            flags = ["--clobber"] if name == "checksums.txt" else []
            pub.run("gh", "release", "upload", tag, assets/name, "--repo", pub.REPO, *flags)
        after = pub.api(f"releases/tags/{tag}")
        release_id, identities = snapshot(after, tag)
        final = assets / "published"
        final.mkdir()
        if (release_id != before[0] or pub.tag_commit(tag) != commit
                or any(identities[n] != before[1][n] for n in pub.names(tag, pub.LINUX))
                or not pub.verify_remote(after, tag, commit, pub.DARWIN, final)
                or any((final/name).read_bytes() != (assets/name).read_bytes()
                       for name in ("checksums.txt", *pub.names(tag,pub.LINUX)[1:], metadata, sig))):
            raise ValueError("Remote assets differ from the verified publication.")
    except Exception as error:
        raise ValueError(f"Check partial publication. Original checksums at {backup}. {error}") from error


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group()
    for mode in ("verify-only", "dry-run", "publish"):
        modes.add_argument("--"+mode, action="store_true")
    parser.add_argument("--tag")
    parser.add_argument("--key", type=Path)
    args = parser.parse_args(argv)
    os.chdir(ROOT)
    os.environ.pop("DECK_RELEASE_SIGNING_KEY", None)
    os.environ.pop("DECK_UPDATE_FEED_URL", None)
    prerequisites(args.verify_only)
    if args.verify_only:
        verify()
        return
    if args.tag is not None:
        pub.manifest.validate_tag(args.tag)
    release = pub.api("releases/latest" if args.tag is None else f"releases/tags/{args.tag}")
    tag = release["tag_name"] if args.tag is None else args.tag
    pub.manifest.validate_tag(tag)
    before = snapshot(release, tag)
    commit = checkout(tag)
    with tempfile.TemporaryDirectory() as tmp:
        assets = Path(tmp)
        if pub.verify_remote(release, tag, commit, pub.DARWIN, assets):
            print(f"Verified existing Apple Silicon publication for {tag}.")
            return
        key = args.key or Path(os.getenv("DECK_RELEASE_SIGNING_KEY_FILE", "~/.config/deck-release/ed25519.pem"))
        pem = signing_key(key.expanduser())
        original = (assets / "checksums.txt").read_bytes()
        verify()
        stage(tag, commit, pem, assets)
        if args.publish:
            publish(tag, commit, assets, before, original)
            print(f"Verified all seven assets for {tag}.")
        else:
            print(f"Verified dry run for {tag}. No assets uploaded.")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, OSError, subprocess.SubprocessError) as error:
        sys.exit(f"release-macos: {error}")
