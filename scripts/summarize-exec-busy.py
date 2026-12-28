#!/usr/bin/env python3
"""Report ETXTBSY executable launch failures from a failed Rust test log.

Usage: scripts/summarize-exec-busy.py LOG [JOB_URL]

Prints Markdown for a CI job summary, or nothing when the log has no such
failure. It prints only fixed text and test names, never log lines, so output
a test captured cannot reach the summary.
"""
from pathlib import Path
import re
import sys

ANSI = re.compile(r"\x1b\[[0-9;]*m")
FAILED_TEST = re.compile(r"---- ([\w:]+) stdout ----")
END_OF_OUTPUT = re.compile(r"failures:|test result: .*")
# rustc and Clippy quote source as `12 | code`; that is not a launch failure.
SOURCE_SNIPPET = re.compile(r"\s*\d+\s*\|")
CAUSES = (
    (re.compile(r"\bspawn(Sync)?\b.*\bETXTBSY\b"), "Node `spawn ETXTBSY`"),
    # Also matches the Debug form, `kind: ExecutableFileBusy, message: "Text file busy"`.
    (re.compile(r"Text file busy"), "`Text file busy` (os error 26)"),
)


def find_failures(log: str) -> list[tuple[str | None, str]]:
    """Return unique (test, cause) pairs; test is None outside a failed test's output."""
    found: dict[tuple[str | None, str], None] = {}
    test = None
    for line in ANSI.sub("", log).splitlines():
        if header := FAILED_TEST.fullmatch(line):
            test = header[1]
        elif END_OF_OUTPUT.fullmatch(line):
            test = None
        elif not SOURCE_SNIPPET.match(line):
            for pattern, cause in CAUSES:
                if pattern.search(line):
                    found[test, cause] = None
    return list(found)


def render(failures: list[tuple[str | None, str]], job_url: str = "") -> str:
    if not failures:
        return ""
    lines = [
        "### Executable busy (ETXTBSY)",
        "",
        "Linux refused to run a file that was still open for writing.",
        "",
    ]
    for test, cause in failures:
        lines.append(f"- {f'`{test}`' if test else 'Outside a failed test'}: {cause}")
    if job_url:
        lines += ["", f"[Job log]({job_url})"]
    return "\n".join(lines) + "\n"


def main() -> None:
    log = Path(sys.argv[1]).read_text(encoding="utf-8", errors="replace")
    job_url = sys.argv[2] if len(sys.argv) > 2 else ""
    sys.stdout.write(render(find_failures(log), job_url))


if __name__ == "__main__":
    main()
