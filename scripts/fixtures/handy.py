#!/usr/bin/python3
"""A local CLI double. Only record selection, never audio or transcripts."""
import json
import os
import stat
import sys

root = os.path.dirname(__file__)
with open(os.path.join(root, "catalog.json")) as catalog:
    models = json.load(catalog)
args = sys.argv[1:]
if args == ["--list-models", "--json"]:
    print(json.dumps(models))
else:
    assert args[0] == "--transcribe-file" and args[2] == "--json"
    model = models[0]["id"]
    assert args[3:] in ([], ["--model", model])
    audio = args[1]
    assert stat.S_IMODE(os.stat(os.path.dirname(audio)).st_mode) == 0o700
    assert stat.S_IMODE(os.stat(audio).st_mode) == 0o600
    with open(audio, "rb") as wav:
        assert wav.read(4) == b"RIFF"
    with open(os.path.join(root, "calls"), "a") as calls:
        calls.write(("default" if len(args) == 3 else args[4]) + "\n")
    print(json.dumps({"model": model, "text": "", "bound_backend": "cpu"}))
