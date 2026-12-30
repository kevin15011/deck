import unittest
from pathlib import Path
from unittest.mock import patch

import release_publication as publication

ROOT = Path(__file__).resolve().parents[1]


class WorkflowTests(unittest.TestCase):
    def test_linux_only(self):
        ci, release = [(ROOT / ".github/workflows" / f"{name}.yml").read_text()
                       for name in ("ci", "release")]
        for workflow in (ci, release):
            self.assertNotRegex(workflow.lower(), "macos|darwin|matrix")
        self.assertIn("ubuntu-24.04", ci)
        self.assertIn('DECK_UPDATE_DISABLED: "1"', ci)
        self.assertIn("ubuntu-22.04", release)
        self.assertIn("checksums --target x86_64-unknown-linux-gnu", release)
        self.assertIn("concurrency:", release.split("  publish:")[1])
        self.assertIn("release_publication.py", release)
        self.assertIn('refs/tags/${expected_tag}^{commit}', release)
        self.assertIn('"$tagged" != "$head"', release)

    def test_delayed_and_current_publications(self):
        for higher in (True, False):
            releases = [dict(tag_name="v2.10.0", draft=False, prerelease=not higher),
                        dict(tag_name="v2.20.0", draft=True, prerelease=False)]
            with patch.object(publication, "api", return_value=[[], releases]), \
                    patch.object(publication, "tag_commit", return_value=None), \
                    patch.object(publication, "run") as run:
                publication.publish_linux("v2.9.0", "a"*40, True)
                args = [str(a) for a in run.call_args.args]
                self.assertIn("--latest=false" if higher else "--latest", args)
                self.assertCountEqual([Path(a).name for a in args if a.startswith("release-assets/")],
                    ["deck_v2.9.0_linux-x64", "checksums.txt", "deck-update-x86_64-unknown-linux-gnu.json",
                     "deck-update-x86_64-unknown-linux-gnu.json.sig"])

    def test_existing_tag_conflict_never_creates(self):
        with patch.object(publication, "api", return_value=[[]]), \
                patch.object(publication, "tag_commit", return_value="b"*40), \
                patch.object(publication, "run") as run:
            with self.assertRaises(ValueError):
                publication.publish_linux("v2.9.0", "a"*40, True)
            run.assert_not_called()
