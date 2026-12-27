A diagram's source is a flow spec in YAML. Unknown fields, kinds, ports, verbs or arguments make it invalid, and an invalid diagram is not shown. Use only what is listed here.

- Root: `version: 1`, `title`, `parts`, `rails`, `cards`, `story`. Leave out positions: the layout is automatic.
- Part: `{id, kind, label}`. The kind is the mechanism, the label is the name in the code. Three to seven parts.
- Rail: `{id, from: partId.port, to: partId.port, label}`, always from an out port to an in port.
- Card: `{id, token, label, origin}`: something that travels. `origin` is the part it starts at.
- Beat, in `story`: `{id, caption, steps}`. One event or consequence per caption. Give every beat an id. Three to six beats.
- Step: `{verb, part, card, via, args}`. `via` is a rail that ends at this part, and brings the card from the part at its other end, where the card must be. A part that a card comes to needs `via`; a part where it already is does not. `with: true` runs a step together with the one before.
- IDs start with a letter and hold only letters, digits, `_` and `-`. Quote text that holds `: ` or `#`.
- A port takes only its tokens. A card keeps its token until a verb changes it.

To compare before and after, mark parts and rails `change: added`, `changed` or `removed`, and steps `change: added` (only after) or `removed` (only before). A caption may then be `{before: "…", after: "…"}`.

Kinds, with their ports and verbs. `*` marks a verb that takes a card: name it.

| kind | job | ports | verbs |
|---|---|---|---|
| client | asks, then renders | out `request` (request, payload); in `result` (result) | `send`*, `wait`, `render`* `{outcome: ok/error}` |
| source | emits work | out `out` (request, data, payload) | `send`* |
| worker | runs one job | in `in` (request, data, payload); out `out` (result) | `stage`* takes the card, `finish`* releases it as a result, `fail` `{reason}` |
| transform | changes a shape | in `in` (data, payload, request); out `out` (data) | `transform`* `{to: text, outcome: ok/error, reason}`: the card leaves as data |
| router | picks one way out | in `in` (request); out `r1`, `r2`, `r3` (request) | `decide`* `{to: r1/r2/r3}` (required) |
| guard | allows or denies | in `in` (request); out `allow` (request), `deny` (request) | `decide`* `{outcome: allow/deny}` |
| schema | checks a shape | in `in` (data, payload, request); out `out` (data, payload) | `validate`* `{outcome: ok/invalid, reason}` |
| queue | first in, first out | in `in` (request, data, payload); out `out` (request, data, payload) | `send`* takes a slot, `drain`* delivers it |
| store | keeps records | in `in` (data, request, payload); out `out` (data, result) | `record`* `{outcome: ok/conflict}`, `read`* `{row: text, outcome: ok/missing}`: the card leaves as data |
| cache | answers from memory | in `in` (request, data); out `answer` (data, result), `origin` (request) | `read`* `{key: text}`, `miss`* |
| lock | one holder at a time | in `in` (request); out `out` (request, result) | `acquire`*, `release`* |

Example:

```yaml
version: 1
title: A bad row no longer empties the list
parts:
  - {id: caller, kind: client, label: vtb list}
  - {id: rows, kind: store, label: tasks table}
  - {id: decode, kind: worker, label: decode_row}
rails:
  - {id: ask, from: caller.request, to: rows.in}
  - {id: raw, from: rows.out, to: decode.in, label: one row}
  - {id: listed, from: decode.out, to: caller.result}
cards:
  - {id: good, token: request, label: list tasks, origin: caller}
  - {id: bad, token: request, label: malformed row, origin: caller}
story:
  - id: good-row
    caption: A row that decodes is listed.
    steps:
      - {verb: send, part: caller, card: good}
      - {verb: read, part: rows, card: good, via: ask}
      - {verb: stage, part: decode, card: good, via: raw}
      - {verb: finish, part: decode, card: good}
      - {verb: render, part: caller, card: good, via: listed}
  - id: bad-row
    caption: A row that does not is skipped, and the rest still show.
    steps:
      - {verb: send, part: caller, card: bad}
      - {verb: read, part: rows, card: bad, via: ask}
      - {verb: stage, part: decode, card: bad, via: raw}
      - {verb: fail, part: decode, args: {reason: malformed}}
```
