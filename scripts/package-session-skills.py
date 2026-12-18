"""Generate session resources exclusively from the visible standalone bundle."""
import argparse
import hashlib
import json
from pathlib import Path
import tarfile

assets = Path(__file__).resolve().parents[1] / "crates/host/assets"
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--source", type=Path, help="Verify the original Deck 1 source against the bundle")
parser.add_argument("--check", action="store_true")
args = parser.parse_args()
entries = []
with tarfile.open(assets / "standalone-skills-v1.tar.gz") as archive:
    manifest = json.load(archive.extractfile("manifest.json"))
    if manifest["skills"].keys() & manifest["retiredDesignSkills"].keys():
        parser.error("Retired skill in visible catalog")
    for name, skill in sorted(manifest["skills"].items()):
        resources = {}
        for path, spec in sorted(skill["files"].items()):
            if Path(path).suffix not in {".md", ".json", ".txt"}:
                continue
            if args.source:
                original = (args.source / name / path).read_bytes()
                if hashlib.sha256(original).hexdigest() != skill["legacy"][path]:
                    parser.error(f"Rebuild the standalone bundle first: {name}/{path}")
            data = archive.extractfile(f"skills/{name}/{path}").read()
            if hashlib.sha256(data).hexdigest() != spec["sha256"]:
                parser.error(f"Invalid resource digest: {name}/{path}")
            if len(data) > 256 * 1024:
                continue
            try:
                text = data.decode()
            except UnicodeError:
                continue
            resources[path] = {"text": text, "sha256": spec["sha256"]}
        if "SKILL.md" not in resources:
            parser.error(f"Missing session skill: {name}")
        entries.append({"name": name, "description": skill["description"],
                        "source": f"deck/skills/external/{name}", "resources": resources})

destination = assets / "session-skills.json"
package = json.dumps({"version": 1, "skills": entries}, ensure_ascii=False, separators=(",", ":")) + "\n"
if args.check:
    if destination.read_bytes() != package.encode():
        parser.exit(1, "Session skill bundle is out of date\n")
else:
    destination.write_bytes(package.encode("utf-8"))
print(len(entries), "skills;", sum(len(e["resources"]) for e in entries), "resources")
