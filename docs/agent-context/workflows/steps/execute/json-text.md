# JSON and text helpers

Execute scripts validate values against JSON Schemas, read JSON out of an
agent's prose, and cut text to a byte budget under `vtb::json` and
`vtb::text`. These are pure local operations; they do not add filesystem,
network, or process access, and they replace shelling out to `python3` for
the same work.

## Validating against a JSON Schema

```rhai
let schema = #{
    type: "object",
    required: ["verdict"],
    properties: #{ verdict: #{ enum: ["approve", "revise"] }, notes: #{ type: "array", items: #{ type: "string" } } },
};
let report = vtb::json::validate(#{ verdict: "maybe", notes: ["ok", 3] }, schema);
```

`validate(value, schema)` returns `#{ ok, errors }`. `ok` is `true` when the
value conforms. Each error is `#{ path, message }`, where `path` is the JSON
pointer of the failing value (`""` for the value itself, `/notes/1` for the
second note). Errors are sorted by path, then message, so the same value and
schema always report the same list. The example reports `/notes/1` and
`/verdict`.

The schema is compiled by the same validator that checks an execute step's
`output_schema`, without fetching remote `$ref`s. A schema that does not
compile, a value or schema that is not JSON (functions, non-finite floats,
custom types), a value over 1 MiB or a schema over 64 KiB as JSON are
`invalid`. A non-conforming value is not an error; check `ok`.

## Reading JSON out of text

```rhai
let answer = vtb::json::extract(steps.review.output);
```

`extract(text)` parses `text` as JSON when the whole of it, trimmed, is JSON.
Otherwise it reads the last fenced block tagged `json` (any case) whose
fences start lines, the same block an LLM step's fenced output is validated
from. Untagged fences are ignored. It returns the parsed value: a map, array,
string, number, boolean or `()` for `null`.

Text without such a block, a block that is not valid JSON, an integer outside
Rhai's signed 64-bit range, a non-string argument, and text over 1 MiB are
`invalid`.

## Cutting text to a byte budget

```rhai
let cut = vtb::text::truncate_bytes("naïve 🦀", 8);
```

`truncate_bytes(text, max_bytes)` returns `#{ text, cut_short }`: the longest
prefix of `text` that is at most `max_bytes` UTF-8 bytes and does not split a
character, and whether it is shorter than `text`. The example keeps
`"naïve "` (7 bytes): the crab takes four more. It counts bytes, not
characters or columns, so it may split a combining sequence. A negative or
non-integer budget and a non-string text are `invalid`.

`vtb::code::split_changes` cuts hunk patches the same way; see
[Splitting a worktree's changes](host-code.md).

## Related

[Regex and time helpers](regex-time.md) · [Context bindings and output](input-output.md) ·
[Limits and cancellation](limits.md)
