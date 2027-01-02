# Sacrum Configuration

This document describes the configuration format for the Sacrum backend used by Vertebrae clients.

## Configuration File

The Sacrum client reads `config.toml` from Vertebrae’s platform configuration
directory (for example, `~/.config/vertebrae/config.toml` on Linux and
`~/Library/Application Support/vertebrae/config.toml` on macOS).

### Format

```toml
[sacrum]
url = "<backend-url>"
token = "<api-token>"

[typesafe]
api_key = "<typesafe-api-key>"
url = "https://api.typesafe.ai/v1/systemone"

[resource_limits]
cpu_cores = 8
memory_mib = 16384
disk_mib = 102400
accelerators = { cuda = 1 }

[[capability_checks]]
kind = "service"
name = "redis"
command = ["redis-cli", "ping"]

[providers.openrouter]
harness = "claude"
base_url = "https://openrouter.ai/api"
api_key_env = "OPENROUTER_API_KEY"
models = ["moonshotai/kimi-k2", "z-ai/glm-5"]
default_model = "moonshotai/kimi-k2"
```

### Fields

`[sacrum]`

- **url** (optional): The base URL for the Sacrum API server
  - Default: `https://vertebrae.dev`
  - A GUI-managed local backend uses its loopback URL and selected host port.

- **token** (required unless using `VTB_TOKEN`): Bearer token for GraphQL requests and Phoenix channel authentication. Do not print or commit it.

`[typesafe]`

- **api_key_secret** (optional): UUID reference to an API key in this OS user's
  Vertebrae credential store. The GUI creates this reference when setting or
  migrating an API key; the secret itself is not stored in TOML.
- **api_key** (optional, legacy): Server-side API key for TypeSafe System One requests.
  The daemon reads it from the shared `config.toml` for each new request. Protect this file
  as a credential store; Vertebrae writes it with owner-only permissions on
  Unix. The daemon redacts it from Debug output and diagnostics. Do not print or
  commit the key.

- **url** (optional): Full TypeSafe System One HTTP(S) endpoint URL. Requests
  POST to this URL exactly as configured; Vertebrae does not append a path.
  Default: `https://api.typesafe.ai/v1/systemone`. URLs with credentials,
  query strings, or fragments are rejected.

`[resource_limits]`

The most that tasks with resource requests may reserve on this machine, all
together. Each entry is optional. An absent one is limited only by what the
machine has, and 0 keeps such tasks away. The daemon reads the section again for
each step and heartbeat. While the file is invalid, it starts no task that
requests resources. See [Architecture](architecture.md#resources).

- **cpu_cores**: Logical cores
- **memory_mib**, **disk_mib**: MiB of memory and of free disk space
- **accelerators**: Devices by kind. Only `cuda` is detected.

`[[capability_checks]]`

Commands that tell whether a tool or service works here, for what the daemon does not
[check itself](architecture.md#tools-and-services). Project policies can then require it by
name. Only this file can name a command; Sacrum and repositories cannot. It runs as you,
unsandboxed, with the daemon's environment and the login shell's `PATH`.

- **kind** (required): `tool` or `service`
- **name** (required): Up to 64 lowercase letters, digits, dots, dashes, underscores and
  plus signs. Names that look like credentials are refused.
- **command** (required): The program and its arguments, without a shell. The program is a
  name on the `PATH` or an absolute path.
- **project_id** (optional): Runs in this project's checkout and counts only for that
  project. Otherwise the command runs in your home directory and counts for all projects.
- **timeout_seconds** (optional): 1 to 10, by default 5
- **cache_seconds** (optional): 20 to 300, by default 60. How long a result is used before
  the command runs again, with the next heartbeat.

| Outcome | Reported |
|---|---|
| Exit code 0 | `ready` |
| Another exit code | `unavailable` |
| Too slow, killed or not startable | `unknown` |

If the command prints nothing but a version such as `7.4.1`, that is reported too. Other
output is dropped, also from the log. Processes it leaves in its process group are killed.

A check replaces the built-in one of the same kind and name, in its project or everywhere.
There can be 32, each of another name, kind or project. The daemon reads the section again
with each heartbeat. An invalid entry makes the whole file invalid, and while it is, the
daemon reports no tools or services, so that earlier reports expire.

`[decision_model]`

Optional machine-wide selection for future background decisions about file edits,
worktrees and session-ticket context. Configure it under **Settings → Decision
Model**. It is independent of conversational defaults and workflow step models.

```toml
[decision_model]
enabled = true
provider = "openai" # built-in ID, or an existing [providers.<id>] profile
model = "gpt-5"
```

- **enabled** defaults to `false`. Disabled selections are retained but not
  resolved, so a stale optional selection does not break ordinary work.
- **provider** and **model** are required when enabled. The provider selects its
  existing harness; there is no separate harness, endpoint or credential setting.
  Custom models must be in that profile's `models` list. Built-ins use the
  existing provider/model validation rules. Unrecognized/removed selections fail
  resolution explicitly; there is no fallback to the chat model.
- GUI model choices reuse configured profiles and discovered chat catalogs.
  When a built-in provider has no discovered catalog, enter its exact model ID.
- `HarnessRuntimeFactory::resolve_decision_model` resolves this role against the
  factory's provider snapshot without processes or credential access.
  `create_decision_runtime` uses the existing adapter construction and credential
  precedence above, returning ordinary unavailable/credential errors. It sends
  no inference request. Callers must check capabilities required by their
  eventual decision protocol, rather than assuming every harness supports the
  TypeSafe structured-inference API.
- Future callers should load one shared config snapshot per new decision request
  and build their usual factory from that same snapshot. Changes then affect new
  requests; in-flight requests retain their selected model/provider settings.
  There are no decision-role environment overrides. Provider credential and
  endpoint overrides retain their existing precedence.

This delivers configuration and runtime selection only. Tool classification,
filesystem change capture, inferred session associations and diff rendering are
not activated. Explicit task/worktree assignments remain authoritative; future
inferred associations must retain their provenance and use filesystem evidence
for displayed patches.

`[daemon]`

No daemon-side Rhai concurrency settings are currently supported. The backend
dispatcher controls execute-step concurrency.

`[projects.<slug>]`

No longer read once the daemon has stored the projects in its database. See
[Project checkouts](#project-checkouts).

`[providers.<id>]`

For ACP, set `harness = "acp"` on a named provider and supply `executable`
and optional `args`, `env`, and `models`. Desktop chat and daemon inference
use the same profiles. See [ACP provider configuration](architecture.md#harnesses-and-providers).

Custom providers for workflow steps and local chat on this machine. The
built-in providers (`anthropic`, `openai`, `typesafe`) need no entry. IDs use
lowercase letters, digits, `-`, and `_`; built-in names and their aliases
(`claude`, `codex`, `system-one`, …) are reserved.

- **harness** (required): `claude`, `codex`, or `typesafe` — the runtime that
  talks to this provider.
- **models** (required): The exact model IDs this provider serves. Steps and
  chats using the provider may only select these; built-in catalog prefix rules
  never apply.
- **default_model** (optional): Used when no model is selected; must be listed
  in `models`. Defaults to the first entry.
- **base_url** (`claude`/`codex`): API base URL. Claude receives it as
  `ANTHROPIC_BASE_URL`; Codex receives it as
  `model_providers.<id>.base_url`.
- **url** (`typesafe`): Full System One endpoint URL, with the same semantics
  as `[typesafe].url`.
- **api_key_secret** (optional): UUID reference to an API key in the local OS
  credential store. GUI-entered API keys use this field instead of plaintext.
- **api_key_env** / **api_key** (legacy inline key): The credential. A nonblank value
  of the named environment variable (read from the daemon's or GUI's process
  environment) wins over `api_key_secret`, which wins over the legacy literal
  `api_key`. A missing or inaccessible explicit OS reference fails the run;
  it never falls back to plaintext. A configured but missing `api_key_env`
  without any usable credential fails the run. Claude receives it as
  `ANTHROPIC_AUTH_TOKEN` (with `ANTHROPIC_API_KEY` cleared); Codex App Server
  threads receive it as a per-thread `experimental_bearer_token` (one-off
  `codex exec` processes read it through a generated `env_key`); TypeSafe
  sends it as its bearer key instead of the `[typesafe]` section. Debug output
  and diagnostics redact it.
- **env** (`claude`/`codex`, optional table): Extra environment for the
  harness process; for Codex App Server threads, tool-execution environment
  sent per thread. Values are redacted from Debug output.
- **wire_api** (`codex`, optional): `chat` or `responses`.

Codex custom providers are defined entirely here; Vertebrae passes them as a
per-thread `model_providers.<id>` config table on every `thread/start` and
`thread/resume` (one-off CLI processes get `-c model_providers.<id>.*`
overrides), so `~/.codex/config.toml` needs no edits. `claude`/`codex` providers appear in the local chat provider picker;
`typesafe` providers are step-only. A step whose provider is not configured on
the executing daemon, or whose explicit harness disagrees with the provider's,
fails with a descriptive error. Like `[typesafe]`, provider profiles are
read for each new GUI session/title request and daemon execution. Existing
sessions keep the configuration and credential they started with. GUI saves
refresh provider/model pickers for sessions that have not started. New custom
provider IDs are advertised on the daemon's next application heartbeat (within
30 seconds); binary and skill discovery remain startup-scoped.

### OS credential storage for provider API keys

Settings → Providers & Models stores newly entered or replaced API keys in
macOS Keychain (generic password entries), Linux Secret Service, or Windows
Credential Manager under service `dev.vertebrae.api-keys`. macOS Passwords.app's
Password AutoFill database is a separate interface; these are application-owned
Keychain entries. TOML contains only `api_key_secret = "<uuid>"`.

Existing inline API keys continue to work. Choose **Move saved key to OS
credential store** to migrate without displaying or retyping the key. No key is
migrated automatically. Saving first writes and verifies a fresh OS entry, then
publishes its reference. A stale or failed config write retains the old key.
Clearing/replacing removes an old OS entry only after a successful config save
and only when no remaining configured provider references it. Cleanup failures
are reported, and uncertain file activation retains staged entries for recovery.

The GUI and daemon must run as the same OS user with access to the same unlocked
store. macOS may require permission for both executables. Linux requires a
running Secret Service implementation (for example GNOME Keyring or a compatible
KWallet service) and the user's D-Bus session; headless daemons can instead use
explicit environment credentials. There is no automatic plaintext fallback.
References are machine/user-local; copying a config file does not transfer keys.

Provider settings apply to new sessions and requests without restarting the
GUI or daemon. Each request captures its selected key under a shared config
read lock before a save can retire the previous reference. Existing sessions
already holding a key keep it; subsequent requests use the updated reference. Stored key values are never returned to the Settings frontend. Backend
connection tokens, provider environment values and protected daemon enrollment
credentials are outside this provider-API-key feature and retain their existing
storage contracts.

## Environment Variables

- **VTB_URL**: Overrides `[sacrum].url`
- **VTB_TOKEN**: Overrides `[sacrum].token`
- **VTB_PROJECT_ID**: Overrides path-based project resolution and uses the given Sacrum project ID directly
- **TYPESAFE_API_KEY**: A nonblank value overrides `[typesafe].api_key_secret`
  and the legacy `[typesafe].api_key`. When no environment override is present,
  an explicit OS reference takes precedence over the inline key. Missing or
  inaccessible referenced credentials fail explicitly; no plaintext fallback is used.
- **TYPESAFE_BASE_URL**: Overrides `[typesafe].url` and preserves the legacy
  base URL behavior: Vertebrae appends `/v1/systemone` to this value. If it is
  unset, the daemon uses `[typesafe].url`, then the default endpoint above.

The daemon captures current file-backed TypeSafe settings for every new
inference request. Environment overrides retain precedence and are supplied by
the daemon process environment; changing that environment still requires a new
process. Credentials remain local to runtime construction and are not copied
into task/workflow data, `AgentConfig`, or provider-neutral request configuration.
Malformed or unreadable config fails new requests explicitly rather than using a
stale cached provider; correcting the file allows the next request to recover.

## Backend ownership

Remote and local account-authenticated clients use exactly the same
`[sacrum].url` and `[sacrum].token` fields. The CLI, GUI, and `sacrum-client`
remain transparent consumers of those fields. An enrolled standalone daemon
uses its protected `daemon.toml` endpoint and access/refresh token pair instead.

## Standalone daemon enrollment

A daemon needs neither the GUI nor a backend to run. Unenrolled or offline, it
still serves local chats and stored data. Enrollment only adds workflow runs from
Sacrum.

### Install without the GUI

Unpack the [Headless package](releases.md) for the machine and run its installer as
the user who will use the daemon:

```bash
tar -xzf vertebrae-headless-<version>-<build>-<target>.tar.gz
./vertebrae-headless-<version>-<build>-<target>/vtb-daemon install
```

It asks nothing. It puts all four tools in `~/.local/bin` and starts the daemon as a
service: the systemd user unit `vertebrae-daemon` on Linux, the LaunchAgent
`com.vertebrae.daemon` on macOS. It succeeds only after that daemon has answered.
Then enroll the machine in one of the two ways below and restart the service.

- **Running it again**, also from another package, replaces the tools and restarts the
  same service, which ends work that is running. Configuration, enrollment, chats and
  your changes to the service definition are kept.
- **Nothing changes** when a tool does not run on the machine, for example from the
  package of another platform, or when the service cannot be managed. If the new daemon
  does not start, the previous tools come back under the rules in
  [Going back](update-recovery.md#going-back). Otherwise fix the reported cause and
  install again.
- **A daemon you started yourself** has to be stopped first.
- **Tools you copied** to `~/.local/bin` are not replaced. Remove the file that the
  error names.
- **Linux** needs a systemd user session, so log in as the user instead of using `su`.
  The installer runs `loginctl enable-linger`, which keeps the daemon running after you
  log out, and warns when that is not permitted.
- **macOS** runs the service only while the user is logged in on the Mac. Turn on
  automatic login for a Mac without a display. The installer itself also works over SSH.

Run every command as the user that runs the daemon. If the daemon runs with
`--data-dir`, pass the same one before the subcommand:
`vtb-daemon --data-dir <dir> register …`.

### Location

The machine enrolls as its *location*: the UUID in its `local-chat.db`, described in
[Installation identity](architecture.md#installation-identity). Enrolling creates
the UUID if the daemon has never started. Sacrum binds one daemon per account to a
location and never moves the binding. Host names and daemon names play no part in it.
A Sacrum without locations (exchange v2) still enrolls daemons, but without the binding:
`register` reuses only the daemon that this machine's `daemon.toml` names at that
endpoint, so switching accounts there adds a daemon each time. Update Sacrum, then
register again to bind the daemon.

### Enroll with an account token

This is what the GUI's machine setup does. Set `[sacrum].url` and `[sacrum].token` in
`config.toml`, then run:

```bash
vtb-daemon register --computer "$(hostname)"
```

The command prints the daemon ID, endpoint, name and location (`null` if it was not
bound) as JSON. It uses the
account's daemon for this location if there is one: that daemon gets new credentials
and keeps its ID and name. Otherwise it creates one. Add `--replace-existing` when the
machine is already enrolled, which covers these cases:

- **Lost, expired or revoked credentials:** the same daemon is enrolled again. Do the
  same if the command was interrupted, because it revokes the old credentials first.
- **The backend did not answer in time:** each step waits at most 15 seconds, then the
  command fails and releases the enrollment lock without changing `daemon.toml`. The
  backend may still have applied the request, so the old credentials can be revoked:
  register again. A first registration can also leave an unused daemon under
  Daemons, which you can unregister there.
- **Another account or backend:** change `[sacrum]`, register, then restart the daemon,
  which otherwise keeps its previous connection. The GUI restarts it for you, in an
  installed app and in a macOS worktree. Each account has its own daemon for the
  location, and switching back finds the earlier one.
- **Enrolled before locations:** the daemon in `daemon.toml` is bound to this location,
  provided the account owns it and it has none. This never happens by itself.
- **Reinstalled GUI or tools:** nothing to do. Enrollment and location are in the
  configuration and data directories, not in the app.

`vtb-daemon registered-name --daemon-id <id>` asks the backend whether that daemon is the
connected account's daemon for this location. `result` is `verified`, `unlinked` (the
account's, without a location; `can_link` tells whether the backend can bind it), `other_account`, `other_location`, or `unverified` when
the backend gave no answer. A matching endpoint alone proves nothing, because several
accounts can share it.

### Enroll with a one-time credential

This keeps the account token off the machine. The GUI issues a one-time bootstrap
credential for a daemon identity under Daemons:

```bash
vtb-daemon enroll --endpoint 'https://sacrum.example.com' \
  --daemon-id '<daemon-uuid>' --token-stdin --bind-location \
  < /path/to/protected-bootstrap-token
```

`--bind-location` binds the daemon to this machine's location and prints the location.
Without it the daemon is enrolled as before locations, which is also the only way on a
Sacrum that has none. Sacrum refuses the
credential if the daemon is bound to another location, or if the account already has a
daemon for this one. In the second case, rotate that daemon's credentials in the GUI and
enroll with its ID.

The input must be a pipe or redirected file; terminal input is rejected to avoid
echoing the secret. Protect any input file with owner-only permissions.

The command calls `/api/daemon/exchange`, then stores the server-issued stable
ID, access token, refresh token and both expiries in the protected sibling file
`daemon.toml` (0600 on Unix), beside the shared configuration. On macOS this
is `~/Library/Application Support/vertebrae/daemon.toml`; on Linux it is normally
`~/.config/vertebrae/daemon.toml`. A daemon running from a checkout on macOS
keeps its own copy under `test-output/macos-gui-home` there. Neither token is ever
printed. Replacing an existing enrollment requires `--replace-existing`. A corrupt
or partial file is reported without its contents and is never replaced automatically.
Enrollment holds a process lock across the exchange and local write, so a competing
enrollment fails before consuming its bootstrap credential. The persistent
`daemon.lock` file is not a credential and must not be deleted to release the lock;
the operating system releases the lock when the enrollment process exits.

On restart, `vtb-daemon` authenticates the Phoenix socket with the stored
`daemon_id` and `access_token`, then joins `daemon:<daemon_id>`. Network
disconnects and channel interruptions retry indefinitely with capped exponential
backoff and jitter. Each WebSocket connection attempt has a 15-second timeout.
A duplicate registration retries because a previous connection can take time to
disappear from the backend. Startup while Sacrum is unreachable retries the same
way instead of exiting. A machine-readable `not_found`, `deregistered`, or equivalent
terminal response means the standalone identity was retired while offline: the
daemon atomically removes both tokens from `daemon.toml`, writes a retired
marker, preserves `daemon.lock`, and stops without entering another retry loop.
Transient and ambiguous responses do not clear credentials and remain retryable.
On restart, a retired marker fails before startup, so the daemon cannot silently
fall back to `[sacrum].token`. Re-enrollment with
`--replace-existing` clears the marker and writes a fresh token pair.
Unexpected supervisor termination exits the executable with a failure status so the
existing service manager can restart it. Restart always reuses the saved identity;
it does not repeat the bootstrap exchange.

### Automatic credential renewal

Access tokens last one hour and refresh tokens last 30 days. Every enrolled daemon
refreshes automatically within five minutes of access-token expiry, checking once
per minute and on reconnect. GraphQL requests send `Authorization: Bearer
<access_token>` and `X-Daemon-ID`; socket connections send `access_token`.
Refresh tokens are used only in the JSON body of `POST /api/daemon/refresh`,
alongside `daemon_id`. A GraphQL HTTP 401 refreshes and retries the request once.
Timer, reconnect and HTTP recovery share one refresh coordinator, so failures
for the same access token produce one refresh request.

The response fields `access_token`, `access_token_expires_at`, `refresh_token`
and `refresh_token_expires_at` are written together to `daemon.toml` with the
same lock and atomic replacement as enrollment (owner-only temporary file,
fsync, rename). Only then does the daemon publish the access token to existing
GraphQL clients and reconnect its socket. Refresh immediately revokes previous
access tokens. Sacrum retires the predecessor refresh token when its successor
pair is first used. A lost response or failed write can therefore be retried
with the persisted predecessor, replacing the unused successor. Transient
failures retry with capped, jittered backoff until refresh-token expiry.
A renewal never overwrites a config re-enrolled in the meantime.

This is a coordinated backend/daemon cutover. Legacy `reconnect_token` configs
cannot authenticate with the new backend and require explicit re-enrollment
with a fresh bootstrap token and `--replace-existing`.

### Re-enrollment required

An expired access token can be refreshed before connecting. An expired refresh
token requires re-enrollment without a connection attempt. When refresh returns
`invalid_credentials` (for example after an owner rotation), the daemon clears
its shared access token and stops credentialed requests and socket connections. In both cases it logs one
`Daemon re-enrollment required` message with the daemon ID and the recovery
command, and keeps running without contacting Sacrum. It does not exit into a
service-manager restart loop. The GUI marks such a daemon in the Daemons
inspector. To recover:

1. In the GUI, open Daemons, select the daemon, and choose **Rotate and
   re-enroll** (or **Re-issue token**). This calls `rotateDaemonCredentials`
   and shows a new one-time bootstrap credential.
2. On the daemon's machine, run the displayed command, which includes
   `--replace-existing`:

   ```bash
   vtb-daemon enroll --endpoint 'https://sacrum.example.com' \
     --daemon-id '<daemon-uuid>' --token-stdin --bind-location --replace-existing \
     < /path/to/protected-bootstrap-token
   ```

If the machine has the account token, `vtb-daemon register --replace-existing` does both.

The waiting daemon detects the new credential in `daemon.toml` within a few
seconds and reconnects without a restart. The daemon never calls
`rotateDaemonCredentials` itself, and credential values never appear in its logs.
The daemon uses the enrolled identity for both daemon-channel command delivery
and project-scoped GraphQL reporting. It does not join project channels or use
`[sacrum].token` for execution. Existing account-token daemon installations
must be enrolled before they can continue executing work.

When the GUI manages a local Docker backend, its private application-data directory
also contains `local-backend/compose.yaml`, `runtime.env`, `api-token`, and
`state.json`. Those files control the Docker target, pinned image, named volume,
loopback port, and startup reconciliation. They are not part of `config.toml`, and
the runtime secrets must never be copied into it.

The GUI creates a fresh stack with PostgreSQL 18, logical replication, migrations,
health checks, generated runtime secrets, and a generated one-shot seed account.
Ready-state startup reuses the existing token and volume. An explicitly confirmed
legacy adoption keeps the `vertebrae-dev_pgdata` PostgreSQL 17 volume and existing
account/token instead of reseeding or upgrading that volume. `vtb-daemon` does not
manage either Docker lifecycle; it only uses the shared connection settings.

## Example Configuration

```toml
# Development configuration
[sacrum]
url = "http://127.0.0.1:<port>"
token = "<local-api-token>"
```

```toml
# Production configuration
[sacrum]
url = "https://vertebrae.dev"
token = "<remote-api-token>"
```

## Project checkouts

Which checkout on this machine belongs to which project is kept in the daemon's
`local-chat.db`. The CLI, GUI and daemon all use it, whether or not the daemon runs.
`vtb init` and the GUI register a checkout. `vtb checkout` does it without contacting
Sacrum, for example on a machine that has no account token:

```bash
vtb checkout list
vtb checkout add vertebrae <project-uuid> /srv/vertebrae  # also moves it
vtb checkout remove vertebrae                             # leaves the files alone
```

A running daemon picks up added, moved and removed projects without a restart. The
path must be an existing directory, which the daemon does not create. The daemon tells
Sacrum which projects have one and whether it is ready, but never its path. Ready are the
root of a repository and a directory committed in one, as a project in a monorepo is. So is
a [folder around several repositories](#projects-with-several-repositories). Any other
directory without Git can be registered and takes work, but Sacrum cannot mark it ready,
so it gets none in a project with `requireLocations`.

### Projects with several repositories

Register the folder around them once on each machine, for example `~/Code/tradebananas`
with `market_processor` and `trade_gateway` in it:

```bash
vtb location origin tradebananas git@github.com:team/market_processor.git  # once per account
vtb checkout add tradebananas <project-uuid> ~/Code/tradebananas           # on each machine
```

The daemon reports the repositories that are declared for the project in Sacrum
(`createProjectRepository`), each with its own commit. It recognizes them by their Git remote, whatever their directories are called. One that is cloned later
is found within about a minute and a half, without registering again. One that is missing
affects only work that needs it.

- Only repositories directly in the folder count. Symbolic links, linked worktrees and
  clones of anything else are ignored, and a folder with more than 512 entries is not read.
- If two clones in the folder have the same remote, Sacrum is told that the daemon cannot
  decide. Keep one.
- The folder is not turned into a repository. The project counts as ready when the
  repository with the project's own origin, set by the first command, is.
- A machine with only one of the repositories can register that one instead of the folder.
  Its siblings are then not looked for.

`vtb` finds the project from anywhere in the folder, and from linked worktrees of its
repositories elsewhere.

### Discovering checkouts

The daemon can also find checkouts itself, under directories you choose:

```bash
vtb location origin vertebrae git@github.com:CamonZ/vertebrae.git  # once per account
vtb checkout root add ~/Code                                       # on each machine
vtb checkout root list
vtb checkout root remove ~/Code
```

The first command authorizes a Git remote for a project and needs Sacrum. A checkout
whose remote is the same repository is then used for the project, whether its URL is
SSH or HTTPS and whatever credentials it has. Its remote is the only one, or `origin` if
there are several, so a clone of a fork is not taken for the original.

Discovery never guesses. Register the checkout yourself with `vtb checkout add` when

- several projects have the same origin, as in a monorepo;
- an origin has several checkouts under the roots;
- another project is registered with the project's slug; or
- the directory has no Git remote on a server.

The daemon logs why it left a checkout out. What you register always wins over what is
found, and a project you removed is not discovered again until you add it. Linked
worktrees, hidden directories, symbolic links and repositories inside others are skipped.

The daemon looks again when it connects and about once a minute. A checkout that moved
under the roots is followed. If a directory cannot be read, or the roots hold more than
20,000 directories, nothing new is associated; choose narrower roots then. Discovery needs
a Sacrum with checkout inventories. It does not let a location run anything: that is still
[your decision](vtb-guide/locations.md).

For a daemon started with `--data-dir <dir>`, run `vtb` with
`VTB_WORKTREE_DAEMON_DIR=<dir>`. Otherwise it changes the default database.

The daemon compares each checkout with the branch its work is integrated into. That is
the default branch of the remote, whatever its name, unless you set the branch your pull
requests go to:

```bash
git config vertebrae.prTarget develop
```

The remote is the only one, or `origin` if there are several. If neither applies, or the
setting is not a branch name, the daemon logs that the checkout's freshness is unknown.
It does not try another branch.

**Upgrading.** Older releases kept the projects as `[projects.<slug>]` entries in
`config.toml`. The new daemon copies them to its database when it first starts, even if
there are none yet. From then on the entries are not read or changed, so adding or
editing them has no effect. They stay in the file for three cases:

- A worktree build has a database of its own and copies the entries when it first
  starts. Later registrations in one installation do not appear in another.
- An older release reads them again after a rollback. It does not know projects
  registered since the upgrade.
- A database restored from a backup made before the upgrade copies them again.

## Configuration Resolution

The CLI resolves configuration in this order:

1. **Base URL**: `VTB_URL`, then `[sacrum].url`, then `https://vertebrae.dev`
2. **API token**: `VTB_TOKEN`, then `[sacrum].token`
3. **Project ID**: `VTB_PROJECT_ID`, otherwise the project whose registered checkout is the longest prefix of the current git root

If required fields are missing, an error will be returned.

The GUI finds the selected project among the [registered checkouts](#project-checkouts) and reads `[sacrum].url` and `[sacrum].token` from the global config file.

Changing backend management in the GUI updates only the connection URL/token and
the GUI’s private local-backend state. It does not add Docker settings to the
shared file. If Docker is unavailable, the local port is occupied, the saved
volume is missing, or the legacy stack is unsafe to adopt, the GUI reports a
diagnostic and leaves existing data in place for recovery.

## Task and Workflow ID Handling

The Sacrum API supports task lookup by both:
- **UUID**: Full unique identifier (e.g., `12345678-1234-5678-1234-567812345678`)
- **short_id**: Human-readable short ID (e.g., `task-123`)

The client passes IDs as-is to the API, allowing Sacrum to handle the lookup.
