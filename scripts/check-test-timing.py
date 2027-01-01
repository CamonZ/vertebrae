#!/usr/bin/env python3
"""Fail when a Rust test waits for time to pass, or asserts how long real time took.

Bounded polls and Tokio's paused clock are recognized. Every other use needs an entry
in docs/rust-test-timing-exceptions.toml, and an entry that no longer matches fails too.
The rules are in docs/rust-test-timing.md. Requires Python 3.11+.
"""
from bisect import bisect_right
from collections import Counter
from dataclasses import dataclass
from functools import cached_property
from pathlib import Path
import re
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[1]
EXCEPTIONS = "docs/rust-test-timing-exceptions.toml"
GUIDE = "docs/rust-test-timing.md"
# The patterns of docs/rust-test-timing-inventory.csv that can need real time.
KINDS = {
    "age-check", "benchmark", "bounded-poll", "child-hold", "file-notification",
    "generous-budget", "hardware", "os-lock", "quiet-window", "random-schedule", "real-pace",
    "real-timeout", "simulated-latency", "virtual-time",
}
ENTRY_FIELDS = ("path", "function", "code", "kind", "reason")

# Features that only tests turn on, so the code behind them never ships.
TEST_FEATURES = {"test-support", "fault-injection"}

LITERAL = re.compile(
    r"""//[^\n]*|/\*|\b(?:br|cr|r)(?P<hashes>\#*)"|"|'(?:\\.[^'\n]*|[^\\'\n])'""")
ATTRIBUTE = re.compile(r"#\s*\[")
ITEM = re.compile(
    r"(?:pub(?:\s*\([^)]*\))?\s+)?"
    r"(?:async|const|enum|extern|fn|impl|mod|static|struct|trait|type|unsafe|use)\b")
MODULE = re.compile(r"(?:pub(?:\s*\([^)]*\))?\s+)?mod\s+(?:r#)?(\w+)\s*([;{])")
FUNCTION = re.compile(r"\bfn\s+(?:r#)?(\w+)")
LOOP = re.compile(r"\b(?:loop\b|while\b|for\b(?=[^;{]*?\bin\b))")
TIMEOUT = re.compile(r"(?<![\w.])(?:timeout|timeout_at)\s*\(")
ASSERTION = re.compile(r"\b(?:debug_)?assert(_eq|_ne)?!\s*[(\[{]|\bif\b")
WAITS = ("sleep", "sleep_until", "sleep_ms", "park_timeout", "interval", "interval_at")
IMPORT = re.compile(r"\buse\s+([^;]+);")
NOW = re.compile(r"((?:\b\w+\s*::\s*)*)\bInstant\s*::\s*now\s*\(\s*\)")
ELAPSED = re.compile(r"\.\s*elapsed\s*\(\s*\)")
LEAVES_LOOP = re.compile(r"\b(?:break|return)\b")
COUNTED = re.compile(r"\bin\s+[\w:]+\s*\.\.=?\s*[\w:]+\s*$")
CLOCK_COMPARISON = re.compile(
    r"(?:\bInstant\s*::\s*now\s*\(\s*\)|\.\s*elapsed\s*\(\s*\))\s*(?:[<>]=?)"
    r"|[<>]=?\s*(?:\w+\s*::\s*)*Instant\s*::\s*now\s*\(\s*\)")
CLOSING = {"(": ")", "[": "]", "{": "}"}


@dataclass(frozen=True)
class Site:
    """One wait or assertion that the rules do not allow on their own."""
    path: str
    line: int
    function: str
    code: str
    problem: str

    @property
    def key(self):
        return site_key(self.path, self.function, self.code)


@dataclass(frozen=True)
class Span:
    start: int
    end: int

    def __contains__(self, offset):
        return self.start <= offset < self.end


@dataclass(frozen=True)
class Loop:
    kind: str
    condition: str
    span: Span
    own_text: str

    @property
    def has_limit(self):
        return bool(COUNTED.search(self.condition)
                    or CLOCK_COMPARISON.search(self.condition + "{" + self.own_text))

    @property
    def leaves_early(self):
        """Whether it ends for another reason than the time that has passed."""
        if LEAVES_LOOP.search(self.own_text):
            return True
        others = [part for part in re.split(r"&&|\|\|", self.condition)
                  if part.strip() and not CLOCK_COMPARISON.search(part)]
        return self.kind == "while" and bool(others)


@dataclass(frozen=True)
class Item:
    """An item or statement with the attributes before it."""
    attributes: tuple
    span: Span


def site_key(path, function, code):
    """What identifies a site. Its line and the way it is formatted do not."""
    return path, function, re.sub(r",(?=[)\]}])", "", re.sub(r"\s+", "", code))


def blank(text):
    return re.sub(r"[^\n]", " ", text)


def block_comment_end(source, start):
    depth, offset = 1, start + 2
    while depth:
        marker = re.compile(r"/\*|\*/").search(source, offset)
        if marker is None:
            return len(source)
        depth += 1 if marker.group() == "/*" else -1
        offset = marker.end()
    return offset


def string_end(source, match):
    if match.group("hashes") is not None:
        closing = '"' + match.group("hashes")
        end = source.find(closing, match.end())
        return len(source) if end < 0 else end + len(closing)

    end = re.compile(r'(?:[^"\\]|\\.)*"', re.DOTALL).match(source, match.end())
    return end.end() if end else len(source)


def mask(source):
    """Blank out comments and literals. Every other character keeps its offset."""
    out, offset = [], 0
    while match := LITERAL.search(source, offset):
        token = match.group()
        if token == "/*":
            end = block_comment_end(source, match.start())
        elif token.endswith('"') and not token.startswith("//"):
            end = string_end(source, match)
        else:
            end = match.end()

        out += [source[offset:match.start()], blank(source[match.start():end])]
        offset = end
    return "".join(out) + source[offset:]


def ships(predicate):
    """Whether a cfg predicate can hold in a build that is not for tests."""
    predicate = predicate.strip()
    call = re.fullmatch(r"(all|any)\s*\((.*)\)", predicate, re.DOTALL)
    if call:
        parts = [ships(part) for part in split_arguments(call.group(2)) if part.strip()]
        return all(parts) if call.group(1) == "all" else any(parts)

    feature = re.fullmatch(r'feature\s*=\s*"([^"]*)"', predicate)
    return predicate != "test" and not (feature and feature.group(1) in TEST_FEATURES)


def split_arguments(text):
    parts, depth = [""], 0
    for character in text:
        depth += (character in "([{") - (character in ")]}")
        if character == "," and depth == 0:
            parts.append("")
        else:
            parts[-1] += character
    return parts


def is_test_only(attribute):
    if cfg := re.fullmatch(r"cfg\s*\((.*)\)", attribute, re.DOTALL):
        return not ships(cfg.group(1))
    return re.match(r"(?:\w+\s*::\s*)*test\b", attribute) is not None


class RustFile:
    def __init__(self, path, source):
        self.path = path
        self.source = source
        self.code = mask(source)
        self.lines = [match.end() for match in re.finditer("\n", source)]

    @cached_property
    def pairs(self):
        """The offset of the bracket that closes each opening one."""
        pairs, opened = {}, []
        for match in re.finditer(r"[()\[\]{}]", self.code):
            if match.group() in CLOSING:
                opened.append(match)
            elif opened and CLOSING[opened[-1].group()] == match.group():
                pairs[opened.pop().start()] = match.start()
        return pairs

    def close(self, opening):
        return self.pairs.get(opening, len(self.code))

    def find_outside_brackets(self, characters, offset):
        """The first of the characters that no bracket opened after the offset encloses."""
        while offset < len(self.code):
            character = self.code[offset]
            if character in characters:
                return offset
            offset = self.close(offset) + 1 if character in CLOSING else offset + 1
        return len(self.code)

    @cached_property
    def items(self):
        items, offset = [], 0
        while match := ATTRIBUTE.search(self.code, offset):
            attributes, offset = [], match.start()
            while match := re.compile(r"\s*#\s*\[").match(self.code, offset):
                end = self.close(match.end() - 1)
                attributes.append(self.source[match.end():end].strip())
                offset = end + 1

            # A comma ends a field, variant or argument, but not an item with two generics.
            start = re.compile(r"\s*").match(self.code, offset).end()
            ends = "{;" if ITEM.match(self.code, start) else "{;,"
            body = self.find_outside_brackets(ends, start)
            end = self.close(body) if self.code[body:body + 1] == "{" else body
            items.append(Item(tuple(attributes), Span(offset, end + 1)))
        return items

    @cached_property
    def test_spans(self):
        if any(is_test_only(match.group(1)) for match in
               re.finditer(r"#!\[(cfg\([^\]]*\))\]", self.source)):
            return [Span(0, len(self.code))]
        return [item.span for item in self.items if any(map(is_test_only, item.attributes))]

    @cached_property
    def functions(self):
        functions = []
        for match in FUNCTION.finditer(self.code):
            body = self.find_outside_brackets("{;", match.end())
            if self.code[body:body + 1] == "{":
                functions.append((match.group(1), Span(match.start(), self.close(body) + 1)))
        return functions

    def function_at(self, offset):
        """The innermost function around the offset."""
        around = [function for function in self.functions if offset in function[1]]
        whole_file = "", Span(0, len(self.code))
        return max(around, key=lambda function: function[1].start, default=whole_file)

    @cached_property
    def loops(self):
        """Every loop, with its text less that of the loops inside it."""
        found = []
        for match in LOOP.finditer(self.code):
            body = self.find_outside_brackets("{;", match.end())
            if self.code[body:body + 1] == "{":
                found.append((match, Span(body, self.close(body) + 1)))

        loops = []
        for match, span in found:
            text = self.code[span.start:span.end]
            for _, other in found:
                if other.start in span and other != span:
                    start, end = other.start - span.start, other.end - span.start
                    text = text[:start] + blank(text[start:end]) + text[end:]
            loops.append(Loop(match.group(), self.code[match.end():span.start], span, text))
        return loops

    def loop_at(self, offset):
        """The innermost loop around the offset in the same function."""
        _, function = self.function_at(offset)
        around = [loop for loop in self.loops
                  if offset in loop.span and loop.span.start in function]
        return max(around, key=lambda loop: loop.span.start, default=None)

    @cached_property
    def timeouts(self):
        """What runs under a timeout: its arguments, and the futures they name."""
        spans = [Span(match.end(), self.close(match.end() - 1))
                 for match in TIMEOUT.finditer(self.code)]
        for span in list(spans):
            name = re.search(r",\s*(?:&mut\s+)?(\w+)\s*,?\s*$", self.code[span.start:span.end])
            if name is None:
                continue
            _, function = self.function_at(span.start)
            future = rf"\blet\s+(?:mut\s+)?{name.group(1)}\s*=\s*async\b[^{{;]*{{"
            futures = list(re.finditer(future, self.code[function.start:span.start]))
            if futures:
                start = function.start + futures[-1].end() - 1
                spans.append(Span(start, self.close(start)))
        return spans

    def has_timeout(self, offset):
        """Whether a timeout is around the offset, or around every call of its function here."""
        name, function = self.function_at(offset)
        if any(offset in span and span.start in function for span in self.timeouts):
            return True
        calls = list(re.finditer(rf"(?<!\bfn )\b{name}\s*\(", self.code)) if name else []
        return bool(calls) and all(
            any(call.start() in span for span in self.timeouts) for call in calls)

    @cached_property
    def imports(self):
        return [match.group(1) for match in IMPORT.finditer(self.code)]

    def line(self, offset):
        return bisect_right(self.lines, offset) + 1

    def text(self, span):
        return " ".join(self.source[span.start:span.end].split())

    def uses_tokio(self, qualifier, name):
        """Whether a name is Tokio's. One that cannot be resolved counts as the real clock."""
        if qualifier:
            return "tokio" in qualifier or (
                qualifier.replace(" ", "") == "time::"
                and any(re.search(r"\btokio\b.*\btime\b", use, re.DOTALL) for use in self.imports))
        return any(re.search(rf"\btokio\b.*\b{name}\b", use, re.DOTALL) for use in self.imports)

    def paused_at(self, offset):
        """Whether the function around the offset runs on a paused Tokio clock there."""
        _, function = self.function_at(offset)
        attributes = [attribute for item in self.items
                      if function.start in item.span
                      and "{" not in self.code[item.span.start:function.start]
                      for attribute in item.attributes]
        if any(re.search(r"\bstart_paused\s*=\s*true\b", attribute) for attribute in attributes):
            return True

        switch = r"\btime\s*::\s*(pause|resume)\s*\(|\b(start_paused)\s*\(\s*true"
        switches = re.findall(switch, self.code[function.start:offset])
        return bool(switches) and switches[-1][0] != "resume"


def is_bounded_poll(file, offset):
    """Whether a wait only paces a loop that looks for a state within a limit."""
    loop = file.loop_at(offset)
    return bool(loop and loop.leaves_early and (loop.has_limit or file.has_timeout(offset)))


def is_watchdog(file, span):
    """Whether an assertion is the limit of a loop, which measures from before the loop."""
    loop = file.loop_at(span.start)
    if loop is None or not loop.leaves_early:
        return False
    before = loop.own_text[:span.start - loop.span.start]
    started = re.findall(r"\blet\s+(?:mut\s+)?(\w+)[^;]*\b(?:Instant|elapsed)\b", before)
    return not any(re.search(rf"\b{name}\b", file.code[span.start:span.end]) for name in started)


def wait_names(file):
    """The name of each wait, by every name it is imported under."""
    names = {name: name for name in WAITS}
    for use in file.imports:
        for name, alias in re.findall(rf"\b({'|'.join(WAITS)})\s+as\s+(\w+)", use):
            names[alias] = name
    return names


def waits(file):
    names = wait_names(file)
    pattern = re.compile(rf"(?<![\w.])((?:\w+\s*::\s*)*)({'|'.join(names)})\s*\(")
    for match in pattern.finditer(file.code):
        qualifier, name = match.groups()
        if re.search(r"\bfn\s+$", file.code[:match.start()][-16:]):
            continue
        # Without a path or an import, an interval is something else.
        original = names[name]
        if original.startswith("interval") and not qualifier and not any(
                re.search(rf"\b{name}\b", use) for use in file.imports):
            continue

        offset = match.start()
        if file.uses_tokio(qualifier, name) and file.paused_at(offset):
            continue
        if not original.startswith("interval") and is_bounded_poll(file, offset):
            continue
        yield Span(offset, file.close(match.end() - 1) + 1), "waits for time to pass"


def clock_readings(file, function):
    """The variables of a function that hold real instants, and those that hold real durations."""
    body = file.code[function.start:function.end]
    instants, durations = set(), set()
    for match in re.finditer(r"\blet\s+(?:mut\s+)?(\w+)\s*(?::[^=;]+)?=(?!=)", body):
        start = function.start + match.end()
        value = file.code[start:file.find_outside_brackets(";", start)]
        if not reads_real_clock(file, start, value, instants):
            continue

        if NOW.fullmatch(value.strip()):
            instants.add(match.group(1))
        elif measures(value):
            durations.add(match.group(1))
    return instants, durations


def measures(text):
    return ELAPSED.search(text) or re.search(
        r"\bInstant\s*::\s*now\s*\(\s*\)\s*(?:-|\.\s*(?:\w+_)?duration_since)"
        r"|duration_since\s*\(\s*(?:\w+\s*::\s*)*Instant\s*::\s*now", text)


def reads_real_clock(file, offset, text, instants):
    """Whether an expression that reads a clock reads one that Tokio has not paused."""
    if not file.paused_at(offset):
        return True
    if any(not file.uses_tokio(match.group(1), "Instant") for match in NOW.finditer(text)):
        return True
    return any(re.search(rf"\b{name}\b", text) for name in instants)


def asserted_conditions(file):
    """What each assertion macro checks, less its message, and each condition to panic."""
    for match in ASSERTION.finditer(file.code):
        start = match.end()
        if match.group() == "if":
            body = file.find_outside_brackets("{;", start)
            if re.compile(r"\{\s*panic!").match(file.code, body):
                yield Span(start, body)
            continue

        arguments = split_arguments(file.code[start:file.close(start - 1)])
        checked = arguments[:2 if match.group(1) else 1]
        yield Span(start, start + len(",".join(checked)))


def clock_assertions(file):
    for span in asserted_conditions(file):
        text = file.code[span.start:span.end]
        _, function = file.function_at(span.start)
        instants, durations = clock_readings(file, function)

        reads_clock = measures(text) or CLOCK_COMPARISON.search(text)
        measured = (reads_clock and reads_real_clock(file, span.start, text, instants)
                    or any(re.search(rf"\b{name}\b", text) for name in durations))
        if measured and not is_watchdog(file, span):
            yield span, "asserts how long real time took"


def module_files(file):
    """Each file a module declaration names, and whether only tests compile it."""
    directory = file.path.parent
    if file.path.name not in {"mod.rs", "lib.rs", "main.rs"}:
        directory /= file.path.stem

    inline = [(match.group(1), Span(match.start(), file.close(match.end() - 1)))
              for match in MODULE.finditer(file.code) if match.group(2) == "{"]
    for match in MODULE.finditer(file.code):
        if match.group(2) == "{":
            continue
        name, offset = match.group(1), match.start()
        attributes = next((item.attributes for item in file.items if item.span.start <= offset
                           and not file.code[item.span.start:offset].strip()), ())
        nested = [module for module, span in inline if offset in span]
        test_only = any(offset in span for span in file.test_spans)

        paths = [re.fullmatch(r'path\s*=\s*"([^"]*)"', attribute) for attribute in attributes]
        if path := next(filter(None, paths), None):
            base = directory.joinpath(*nested) if nested else file.path.parent
            yield (base / path.group(1)).resolve(), test_only
        else:
            base = directory.joinpath(*nested)
            yield (base / f"{name}.rs").resolve(), test_only
            yield (base / name / "mod.rs").resolve(), test_only


def test_files(files):
    """The files that only tests compile: integration tests and modules behind cfg(test)."""
    declared = {path: list(module_files(file)) for path, file in files.items()}
    found = {path for path in files if is_test_target(path)}
    found |= {path for modules in declared.values() for path, test_only in modules if test_only}

    pending = list(found)
    while pending:
        for path, _ in declared.get(pending.pop(), []):
            if path not in found:
                found.add(path)
                pending.append(path)
    return found


def is_test_target(path):
    for parent in path.parents:
        if (parent / "Cargo.toml").exists():
            return path.relative_to(parent).parts[0] in {"tests", "benches"}
    return False


def find_sites(root):
    root = root.resolve()
    paths = sorted(path for path in root.glob("crates/**/*.rs")
                   if not {"target", "node_modules"} & set(path.relative_to(root).parts))
    files = {path: RustFile(path, path.read_text(encoding="utf-8")) for path in paths}
    only_tests = test_files(files)

    sites = []
    for path, file in files.items():
        for span, problem in [*waits(file), *clock_assertions(file)]:
            if path in only_tests or any(span.start in test for test in file.test_spans):
                sites.append(Site(path.relative_to(root).as_posix(), file.line(span.start),
                                  file.function_at(span.start)[0], file.text(span), problem))
    return sorted(sites, key=lambda site: (site.path, site.line))


def read_exceptions(root):
    """The allowed number of each site, and what is wrong with the entries."""
    path = root / EXCEPTIONS
    entries = tomllib.loads(path.read_text(encoding="utf-8")).get("exception", [])
    allowed, errors = Counter(), []
    for entry in entries:
        name = f"{EXCEPTIONS}: {entry.get('path')}: {entry.get('function')}: {entry.get('code')}"
        count = entry.get("count", 1)
        if set(entry) - {"count"} != set(ENTRY_FIELDS) or not all(
                str(entry[field]).strip() for field in ENTRY_FIELDS):
            errors.append(f"{name}: needs exactly {', '.join(ENTRY_FIELDS)} and, if several, count")
            continue
        if entry["kind"] not in KINDS:
            errors.append(f"{name}: kind is not one of {', '.join(sorted(KINDS))}")
        if type(count) is not int or count < 1:
            errors.append(f"{name}: count must be a positive number")
            continue

        key = site_key(entry["path"], entry["function"], entry["code"])
        if key in allowed:
            errors.append(f"{name}: is listed twice; use count")
        allowed[key] += count
    return allowed, errors


def check(root):
    sites = find_sites(root)
    allowed, errors = read_exceptions(root)

    found = Counter(site.key for site in sites)
    for site in sites:
        if found[site.key] > allowed[site.key]:
            errors.append(f"{site.path}:{site.line}: {site.function} {site.problem}: {site.code}")
    for key, count in allowed.items():
        if found[key] < count:
            errors.append(f"{EXCEPTIONS}: {': '.join(key)}: lists {count}, found {found[key]}; "
                          "remove what is gone")
    return sites, errors


def main(root=ROOT):
    sites, errors = check(root)
    if errors:
        print("\n".join(errors), file=sys.stderr)
        print(f"\nWait for an event within a limit, or control the clock; see {GUIDE}. Only a wait "
              f"that needs real time belongs in {EXCEPTIONS}.", file=sys.stderr)
        return 1

    print(f"checked the timing of Rust tests; {len(sites)} documented exceptions")
    return 0


if __name__ == "__main__":
    sys.exit(main())
