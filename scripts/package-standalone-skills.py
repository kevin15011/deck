"""Build or verify Deck's offline standalone skill bundle from a Deck 1 checkout."""
import argparse
import gzip
import hashlib
import io
import json
from pathlib import Path
import re
import stat
import tarfile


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


def build(source):
    registry = (source / "index.ts").read_text()
    ids = set(re.findall(r'\{ skillId: "([a-z0-9-]+)", sourcePath:', registry))
    profiles = json.loads((source / "deck-frontend-design/references/catalog.json").read_text())["profiles"]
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
        description = re.search(r"^description:\s*(.+)$", main.decode(), re.M)
        manifest["skills"][skill] = {
            "description": description[1].strip(" '\"") if description else skill,
            "category": next((name for name, members in groups.items() if skill in members), "engineering"),
            "legacy": legacy,
            "files": {path: {"sha256": digest(content), "mode": mode} for path, content, mode in files},
        }
        for path, content, mode in files:
            payload[f"skills/{skill}/{path}"] = (content, mode)
    payload["manifest.json"] = (json.dumps(manifest, separators=(",", ":"), ensure_ascii=False).encode(), 0o644)
    out = io.BytesIO()
    with gzip.GzipFile(fileobj=out, mode="wb", mtime=0) as compressed, tarfile.open(fileobj=compressed, mode="w") as archive:
        for path, (content, mode) in sorted(payload.items()):
            member = tarfile.TarInfo(path)
            member.size = len(content)
            member.mode = mode
            archive.addfile(member, io.BytesIO(content))
    return out.getvalue(), manifest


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
