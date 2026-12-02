"""Read skill descriptions from YAML front matter. Requires PyYAML."""

import re

import yaml


def skill_description(text, skill):
    front_matter = re.match(r"\A---[ \t]*\r?\n(.*?)\r?\n---[ \t]*(?:\r?\n|$)", text, re.DOTALL)
    if front_matter is None:
        raise ValueError(f"{skill}: missing YAML front matter")
    metadata = yaml.safe_load(front_matter[1])
    description = metadata.get("description") if isinstance(metadata, dict) else None
    if not isinstance(description, str) or description.strip() in {"", ">", ">-", "|", "|-"}:
        raise ValueError(f"{skill}: missing or invalid YAML description")
    return description.strip()
