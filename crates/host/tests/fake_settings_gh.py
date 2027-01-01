#!/usr/bin/python3 -I
import json, pathlib, sys
assert "X-Github-Next-Global-ID: 1" in sys.argv
mode = pathlib.Path(__file__).with_name("gh-error")
if mode.exists():
    if mode.read_text() == "not found":
        print(json.dumps({"errors":[{"type":"NOT_FOUND","path":["repository"]}]}))
    sys.exit(mode.read_text())
repo = dict(id="R_demo", owner=dict(id="O_team", __typename="Organization"),
            defaultBranchRef=dict(name="main"), labels=dict(nodes=[dict(name="approved",id="LA_ok")],
            pageInfo=dict(hasNextPage=False,endCursor=None)))
print(json.dumps(dict(data=dict(repository=repo,u0=dict(id="U_alex",login="alex")))))
