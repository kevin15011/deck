"""Validate the checked-out release version and report the expected tag and push result."""

import json
import os
from pathlib import Path
import re
import subprocess
import tomllib


MANIFEST = Path("crates/host/Cargo.toml")
VERSION_COMPONENT = r"(0|[1-9][0-9]*)"


def version_increased(version, event_path):
    before = json.loads(Path(event_path).read_text(encoding="utf-8"))["before"]
    if not isinstance(before, str) or not re.fullmatch(r"[0-9a-f]{40}", before):
        raise ValueError("Invalid before SHA in main push event.")
    if before == "0" * 40:
        return False

    # A rerun compares against the original push boundary even if main has moved.
    manifest = subprocess.check_output(
        ["git", "show", f"{before}:{MANIFEST.as_posix()}"], text=True
    )
    previous = tomllib.loads(manifest)["package"]["version"]
    if not re.fullmatch(rf"{VERSION_COMPONENT}(\.{VERSION_COMPONENT}){{2}}", previous):
        raise ValueError(f"Previous package version {previous} is not stable.")
    return tuple(map(int, version.split("."))) > tuple(map(int, previous.split(".")))


def main():
    try:
        with MANIFEST.open("rb") as manifest:
            version = tomllib.load(manifest)["package"]["version"]
        expected_tag = f"v{version}"
        if not re.fullmatch(rf"v2\.{VERSION_COMPONENT}\.{VERSION_COMPONENT}", expected_tag):
            raise ValueError(f"Package version {version} is not a stable Deck 2 version.")

        ref = os.environ["GITHUB_REF"]
        increased = False
        if ref.startswith("refs/tags/"):
            tag = os.environ["GITHUB_REF_NAME"]
            if tag != expected_tag:
                raise ValueError(
                    f"Tag {tag} must match the stable Deck 2 package version ({expected_tag})."
                )
        elif ref == "refs/heads/main":
            increased = version_increased(version, os.environ["GITHUB_EVENT_PATH"])
        else:
            raise ValueError(f"Unsupported release ref {ref}.")
    except (KeyError, OSError, TypeError, ValueError, subprocess.CalledProcessError) as error:
        raise SystemExit(str(error)) from None

    print(expected_tag, "true" if increased else "false", sep="\t")


if __name__ == "__main__":
    main()
