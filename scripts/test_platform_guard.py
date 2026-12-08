"""Keep Linux primitives in the platform backend or a deferred compatibility slice."""
import re
import unittest
from pathlib import Path


HOST = Path(__file__).resolve().parents[1] / "crates" / "host" / "src"
LINUX_REFERENCES = re.compile(r"/proc(?:/|(?=['\"]))|\b(?:prctl|SYS_\w*|O_PATH|__errno_location)\b|ld-linux")
DEFERRED = frozenset()

LINUX_CFG = re.compile(
    r'#(?P<inner>!)?\[\s*cfg\(\s*'
    r'(?:(?P<test>all\(\s*test\s*,\s*))?target_os\s*=\s*"linux"\s*\)(?(test)\s*\))\s*\]'
)
ATTRIBUTE = re.compile(r'#\[[^]]*\]')
NON_CODE = re.compile(
    r'//[^\n]*|/\*[\s\S]*?\*/|\br(?P<hashes>\#*)"(?s:.*?)"(?P=hashes)'
    r'|"(?:\\.|[^"\\])*"|\'(?:\\.|[^\'\\])\''
)
BRACE_OR_SEMICOLON = re.compile(r'[{};]')


def linux_ranges(source):
    """Find file and item boundaries for explicit Linux-only cfg attributes."""
    masked = NON_CODE.sub(lambda match: " " * len(match[0]), source)
    ranges = []
    for cfg in LINUX_CFG.finditer(source):
        if masked[cfg.start()] != "#":
            continue
        if cfg["inner"]:
            ranges.append((cfg.end(), len(source)))
            continue
        end = cfg.end()
        while attribute := ATTRIBUTE.match(masked, end + len(masked[end:]) - len(masked[end:].lstrip())):
            end = attribute.end()
        tokens = BRACE_OR_SEMICOLON.finditer(masked, end)
        opener = next(tokens, None)
        if opener is None or opener[0] != "{":
            continue
        depth = 1
        for token in tokens:
            depth += (token[0] == "{") - (token[0] == "}")
            if depth == 0:
                ranges.append((opener.start(), token.end()))
                break
    return ranges


class PlatformGuard(unittest.TestCase):
    def test_linux_primitives_are_isolated(self):
        violations = []
        for file in sorted(HOST.rglob("*.rs")):
            path = file.relative_to(HOST).as_posix()
            if path == "platform/linux.rs" or path in DEFERRED:
                continue
            source = file.read_text(encoding="utf-8")
            references = list(LINUX_REFERENCES.finditer(source))
            if not references:
                continue
            allowed = linux_ranges(source)
            for ref in references:
                if not any(start <= ref.start() < end for start, end in allowed):
                    line = source.count("\n", 0, ref.start()) + 1
                    violations.append(f"{path}:{line}: {ref[0]}")
        self.assertEqual([], violations, "\n".join(violations))

    def test_linux_test_exemption_stops_at_the_end_of_the_item(self):
        source = """
#[cfg(target_os = "linux")]
#[test]
fn present() {
    assert_eq!(format!("/proc/{pid}"), "/proc/1");
}
fn portable() {
    let value = libc::SYS_close_range;
}
"""
        (start, end), = linux_ranges(source)
        self.assertIn("/proc/", source[start:end])
        self.assertNotIn("SYS_close_range", source[start:end])

    def test_linux_production_gate_covers_only_its_item(self):
        source = """
#[cfg(target_os = "linux")]
fn sample() { libc::prctl(); }
fn portable() { libc::SYS_close_range; }
"""
        (start, end), = linux_ranges(source)
        self.assertIn("prctl", source[start:end])
        self.assertNotIn("SYS_close_range", source[start:end])

    def test_cfg_inside_a_comment_does_not_exempt_code(self):
        source = '// #![cfg(target_os = "linux")]\nfn sample() { libc::prctl(); }'
        self.assertEqual([], linux_ranges(source))


if __name__ == "__main__":
    unittest.main()
