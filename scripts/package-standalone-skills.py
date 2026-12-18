"""Build or verify Deck's offline standalone skill bundle from a Deck 1 checkout."""
import argparse
import gzip
import hashlib
import io
import json
from pathlib import Path
import re
import stat
import subprocess
import tarfile
import tempfile

from skill_frontmatter import skill_description


def digest(content):
    return hashlib.sha256(content).hexdigest()


def legacy_files(folder):
    for path in sorted(folder.rglob("*")):
        relative = path.relative_to(folder)
        if any(part.startswith("._") or part.endswith(":Zone.Identifier") for part in relative.parts):
            continue
        if path.is_symlink():
            raise ValueError(f"Unexpected link in Deck 1 skill: {path}")
        if path.is_file():
            yield relative.as_posix(), path.read_bytes(), stat.S_IMODE(path.stat().st_mode)


def package_guidance(payload, manifest):
    """Apply Deck edits to a disposable copy after recording Deck 1 fingerprints."""
    overrides = Path(__file__).resolve().with_name("skill-overrides")
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        for path, (content, _) in payload.items():
            if path.endswith(".md"):
                (root / path).parent.mkdir(parents=True, exist_ok=True)
                (root / path).write_bytes(content)

        # Keep complete replacements separate from contextual edits to long guides.
        # Git rejects stale hunks rather than silently omitting a correction.
        subprocess.run(["git", "apply", "--no-index", "--directory=skills",
                        overrides / "guidance.patch"], cwd=root, check=True)
        for replacement in overrides.glob("*.md"):
            if replacement.stem not in manifest["skills"]:
                raise ValueError(f"Unknown skill override: {replacement.stem}")
            (root / "skills" / replacement.stem / "SKILL.md").write_bytes(replacement.read_bytes())

        for name, skill in manifest["skills"].items():
            for path, spec in skill["files"].items():
                if not path.endswith(".md"):
                    continue
                key = f"skills/{name}/{path}"
                data = (root / key).read_bytes()
                payload[key] = (data, spec["mode"])
                spec["sha256"] = digest(data)
                if path == "SKILL.md":
                    skill["description"] = skill_description(data.decode(), name)
    return archive_bytes(payload, manifest), manifest


def build(source):
    registry = (source / "index.ts").read_text(encoding="utf-8")
    ids = set(re.findall(r'\{ skillId: "([a-z0-9-]+)", sourcePath:', registry))
    profiles = json.loads((source / "deck-frontend-design/references/catalog.json").read_text(encoding="utf-8"))["profiles"]
    design = {p["skillId"] for p in profiles if p["status"] == "bundled"}
    ids.update(p["skillId"] for p in profiles if p["status"] == "bundled" and "source" in p)
    design.update({"deck-frontend-design", "design-lab", "frontend-ui-engineering", "ui-skills-root"})
    groups = {
        "quality": {"code-review-and-quality", "deck-verification", "doubt-driven-development",
                    "judgment-day", "performance-optimization", "playwright-cli", "web-quality-audit"},
        "documentation": {"cognitive-doc-design", "comment-writer", "documentation-and-adrs",
                          "fixing-metadata", "idea-refine", "interview-me"},
        "delivery": {"ci-cd-and-automation", "deprecation-and-migration",
                     "git-workflow-and-versioning", "shipping-and-launch"},
    }
    manifest = {"version": 1, "skills": {}, "retiredDesignSkills": {}}
    deck_root = next(parent for parent in source.resolve().parents if (parent / "skills-lock.json").is_file())
    license_bytes = (deck_root / "LICENSE").read_bytes()
    manifest["licenseSha256"] = digest(license_bytes)
    payload = {"LICENSE.deck1": (license_bytes, 0o644)}
    for skill in sorted(ids):
        files = list(legacy_files(source / skill))
        main = next(content for path, content, _ in files if path == "SKILL.md")
        legacy = {path: digest(content.decode("utf-8", errors="replace").encode()) for path, content, _ in files}
        if skill in design:
            manifest["retiredDesignSkills"][skill] = legacy
            continue
        manifest["skills"][skill] = {
            "description": skill_description(main.decode(), skill),
            "category": next((name for name, members in groups.items() if skill in members), "engineering"),
            "legacy": legacy,
            "files": {path: {"sha256": digest(content), "mode": mode} for path, content, mode in files},
        }
        for path, content, mode in files:
            payload[f"skills/{skill}/{path}"] = (content, mode)
    return package_guidance(payload, manifest)


def archive_bytes(payload, manifest):
    payload["manifest.json"] = (json.dumps(manifest, separators=(",", ":"), ensure_ascii=False).encode(), 0o644)
    out = io.BytesIO()
    with gzip.GzipFile(fileobj=out, mode="wb", mtime=0) as compressed, tarfile.open(fileobj=compressed, mode="w") as archive:
        for path, (content, mode) in sorted(payload.items()):
            member = tarfile.TarInfo(path)
            member.size = len(content)
            member.mode = mode
            archive.addfile(member, io.BytesIO(content))
    return out.getvalue()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, required=True, help="Deck 1 external skills directory")
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    bundle, manifest = build(args.source)
    destination = Path(__file__).resolve().parents[1] / "crates/host/assets/standalone-skills-v1.tar.gz"
    if args.check:
        if destination.read_bytes() != bundle:
            parser.exit(1, "Standalone skill bundle is out of date\n")
    else:
        destination.write_bytes(bundle)
    print(f"{len(manifest['skills'])} standalone skills, {len(manifest['retiredDesignSkills'])} legacy design fingerprints, {len(bundle)} bytes")


if __name__ == "__main__":
    main()
