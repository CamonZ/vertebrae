# Locations

A location is an installation of Vertebrae whose daemon is enrolled in your
account. A project can be enabled at any number of locations, and a location can
have any number of projects. Each combination is switched on its own.

```bash
# Every location with the projects enabled there and their state
vtb location list

# Why a project can or cannot run at each location
vtb location explain vertebrae

# Name the project by slug, name or ID and the location by name or ID
vtb location enable vertebrae studio
vtb location disable vertebrae studio

# Let every location recognize a project's checkouts by their Git remote
vtb location origin vertebrae git@github.com:CamonZ/vertebrae.git
vtb location origin vertebrae --clear

# Machine-readable output
vtb location list --json
```

IDs may be full UUIDs or 8-character short IDs, and a daemon's ID names its
location too. A name that fits more than one project or location is refused.
Setting what is already set changes nothing, so a command whose answer was lost
can be run again.

| State | Meaning |
|---|---|
| `requested` | The location has been offline since the project was enabled |
| `provisioning` | The location is online and has yet to report its checkout, or its last report is more than five minutes old |
| `ready` | The location has a checkout that work can start from |
| `offline` | The location reported before, but is not connected now |
| `failed` | The location has no usable checkout; run `vtb init` in one on that machine |

### Why a project is not available

`vtb location explain <project>` changes nothing and shows what Sacrum knows about
the project at every location, also where you never enabled it.

| Line | Meaning |
|---|---|
| `origin` | The Git remote that checkouts are recognized by |
| `automatic` | Whether Sacrum requires an available checkout when it picks a location |
| `available` | Whether there is one, or the first thing to resolve |
| `connection` | Whether the location is online |
| `discovery` | Whether the location's own search found a checkout |
| `policy` | `enabled`, `disabled by you`, or `undecided` if you did neither |
| `checkout` | What the location last reported: `ready`, `not usable`, `not reported yet`, or that the report is too old |

The last three lines are missing for a location where there is nothing to say. By
default a project does not require an available checkout: Sacrum picks any connected
location, even one where you disabled the project.

With `--json` the result has `requires_checkout` and `locations`. The `checkout` of
each is null or has Sacrum's `discovery` (`unknown`, `present`, `absent`), `policy`
(`undecided`, `allowed`, `denied`), `readiness` (`unknown`, `stale`, `not_ready`,
`ready`), `available` and `discovered_at`.

### Output and effects

With `--json`, `list` returns `locations` (`id`, `daemon_id`, `name`) and
`projects` (`id`, `name`, `slug`, `locations`). A project's `locations` has a
`location_id` and `state` for each place it is enabled; anywhere else it is
disabled. `enable` and `disable` return `project_id`, `location_id` and
`enabled`, and `origin` returns `project_id` and `origin`.

An origin is sent and kept as `host[:port]/path`, without credentials. See
[Discovering checkouts](../SACRUM_CONFIG.md#discovering-checkouts). A discovered
checkout does not enable the project, and one you disabled stays disabled.

Disabling never deletes files, and enabling never creates a checkout. Projects
that do not require locations in Sacrum can still run at one where they are
disabled. A Sacrum without project locations is reported as such.

The GUI has the same switches in the inspector of each daemon on the
[Daemons page](../gui-development.md#real-time-sync).

For a whole setup with two machines, see
[Tickets on Two Installations](distributed-tickets.md).

## Choosing where tasks run

`vtb place` shows and changes where tasks may run. Without options it changes
nothing.

```bash
# What was requested, where the task is, and what stands in the way
vtb place VTB-1 VTB-2

# Pin several tasks to one location; they never run anywhere else
vtb place VTB-1 VTB-2 VTB-5 --at studio

# Let Sacrum pick a location when a run starts, but only one with Xcode
vtb place VTB-3 --auto --require os:macos --require tool:xcode

# Remove all requirements
vtb place VTB-3 --no-requirements
```

| Line | Meaning |
|---|---|
| `requested` | The pinned location, or `automatic` |
| `resolved` | The location a run assigned the task to; it stays there |
| `run` | Shown while the task runs. Its own step counts towards the use of its location |
| `eligible` | Where the task could start now. Sacrum takes the first |
| `blocked` | Sacrum's reason for passing over a location that the task may use |
| `excluded` | A location that Sacrum does not consider because it has no available checkout |

These are Sacrum's own decisions for this moment. They include limits and
[resources](../architecture.md#resources), and reserve nothing, so another task
can take the place first.

`--require` replaces every requirement of the task. The forms are `os:<name>`,
`tool:<name>`, `provider:<name>`, `harness:<name>`, or just the name. The
provider of the current workflow step always counts as one. Sacrum only checks
requirements in a project that has `require_capabilities` turned on, which
Vertebrae cannot do yet; elsewhere `requires` says that they are not enforced.

### Seeing a task's work

In the GUI, **View work** next to a task's location shows the changes in its
worktree and its saved conversations as that location has them, without copying
either. The location must be online, and the project still enabled there. See
[Work at other locations](../gui-development.md#work-at-other-locations).

### Existing worktrees

A task that a run has assigned to a location stays there. Sacrum refuses to pin
it elsewhere until its worktree is given up with `--release-worktree`. That
deletes no files, but the next run starts without them. A task that is already
at the `--at` location keeps its worktree.

### When some tasks fail

Each task is changed on its own, so one refusal does not undo the others. Every
task gets a `change` line, and the command exits with 1 unless all were saved.
A task that is running is refused. When Sacrum does not answer, the change may
or may not have been saved; sending it again is safe.

With `--json`, each of the `placements` has `decisions` in the order Sacrum tries
them. A `reason` of null means that the location can take the task, and `unmet` names
the requirements or resources behind a reason:

| `reason` | Meaning |
|---|---|
| `daemon_unavailable` | Not connected |
| `location_offline` | Connected, but its last report is too old |
| `checkout_not_ready` | No available checkout; `checkout` has the details |
| `location_draining` | Takes no new work |
| `missing_capability` | Does not meet a requirement |
| `location_degraded` | Reports that something it offers is not working |
| `location_saturated` | Runs as many steps as its limit allows |
| `resources_unknown` | Has not lately reported the resources asked for |
| `insufficient_resources` | Has too little left of them |

`excluded` lists the excluded locations. `candidates` is an estimate from the last
reports without limits or resources. Prefer `decisions`.

After a change, `results` has the `outcome` of each task: `saved`, `refused`
(with a `reason`), `not_sent` or `unconfirmed`.

In the GUI, the location under a task's properties opens the same choices for
the task, its open children and any task you add.
