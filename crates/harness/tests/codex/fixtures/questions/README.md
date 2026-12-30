# Codex question captures

Recorded from `codex app-server` 0.180.0. Thread and turn IDs are replaced with
the IDs the mock server uses; everything else is as received.

- `async-message.json`: `gpt-6.3-astra` in the default mode. While the
  turn runs, Codex reads the answer from the next `turn/steer`. It may also end
  the turn first; the answer then starts the next one with `turn/start`.
- `request-user-input.json`: `gpt-5.6-luna` in plan mode. Codex blocks the turn
  on the JSON-RPC response.
