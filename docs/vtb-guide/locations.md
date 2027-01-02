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

### How current a location is

A location that reported a commit has two more lines, whatever its state is:

```text
alpha  ready
       revision  3f2a9c1d04  reported 2m ago
       target    8be01f22aa  main, fetched 1m ago; 3 commits behind
```

`revision` is the commit the location's checkout was at in its last report. An
offline location keeps its last one. `target` is the project's integration branch,
which the daemon on the machine where you run the command fetches into its own
checkout of the project. It compares both there, so every location is measured
against the same tip. The result is up to date, ahead, behind, diverged or unknown.
A location can be ready and behind, or current and offline.

| Unknown because | What to do |
|---|---|
| this machine has no checkout of the project | Run the command on a machine that has one |
| the checkout does not tell its integration branch | See [Project checkouts](../SACRUM_CONFIG.md#project-checkouts) |
| the branch could not be fetched | Check the network and the remote. The daemon tries again after five minutes |
| the branch is still being fetched | Try again |
| the daemon did not answer | Start the current version of the daemon |
| this machine does not have the reported commit | The commit was not pushed, or not fetched here |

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
location, even one where you disabled the project. To change that, see
[Requiring something of a machine](#requiring-something-of-a-machine).

With `--json` the result has `requires_checkout` and `locations`. The `checkout` of
each is null or has Sacrum's `discovery` (`unknown`, `present`, `absent`), `policy`
(`undecided`, `allowed`, `denied`), `readiness` (`unknown`, `stale`, `not_ready`,
`ready`), `available` and `discovered_at`.

### Output and effects

With `--json`, `list` returns `locations` (`id`, `daemon_id`, `name`),
`projects` (`id`, `name`, `slug`, `locations`) and `freshness`. A project's
`locations` has a `location_id`, `state` and `reported` (`revision`, `at`, or null)
for each place it is enabled; anywhere else it is disabled. Its
`checkouts` lists every location that found a checkout or that you decided about,
with the `standing` below, your `policy` and the age of the reports. `freshness` has the
`project_id` and `target` of each project with a reported commit. A `target` with
the `state` `fetched` has `branch`, `revision`, `fetched_at` and, for each reported
commit, `compared` (`revision`, `relation`); one that is `unknown` has a `reason`.
`enable` and `disable` return `project_id`, `location_id` and
`enabled`, and `origin` returns `project_id` and `origin`.

An origin is sent and kept as `host[:port]/path`, without credentials. See
[Discovering checkouts](../SACRUM_CONFIG.md#discovering-checkouts). A discovered
checkout does not enable the project, and one you disabled stays disabled.

Disabling never deletes files, and enabling never creates a checkout. Projects
that [enforce nothing](#requiring-something-of-a-machine) can still run at a
location where they are disabled. A Sacrum without project locations is reported as such.

### In the GUI

The inspector of each daemon on the [Daemons page](../gui-development.md#real-time-sync)
lists the projects found at its location, without anything to switch on first:

| Shown | Meaning |
|---|---|
| Available | Work can start here, if the machine has what the task needs |
| Needs your OK | A checkout was found, but the project only runs at locations you allow |
| Waiting for report | The location has yet to check its files, or did so more than five minutes ago |
| Checkout unusable | The location has a checkout that work cannot start from |
| No checkout | You allowed the project, but the location found no checkout of it |
| Offline | The location is not connected |
| Blocked | You blocked the project here; listed apart under **Blocked by you** |

**Allow** and **Block** are the same as `enable` and `disable`. Only they change
what you decided: finding a checkout, a reconnect or a restart never does. Projects
without a checkout here are folded under **No checkout reported**. Vertebrae does
not clone them.

A location that reported a commit also shows [how current it is](#how-current-a-location-is).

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
| `run` | The state of the active run. A step it has started counts towards the use of its location |
| `runs at` | Where the active run executes, which need not be where the workspace is |
| `waiting` | Why the active run [cannot start yet](#when-a-run-cannot-start) |
| `eligible` | Where the task could start now. Sacrum takes the first |
| `blocked` | Sacrum's reason for passing over a location that the task may use |
| `excluded` | A location that Sacrum does not consider because it has no available checkout |

These are Sacrum's own decisions for this moment. They include limits and
[resources](../architecture.md#resources), and reserve nothing, so another task
can take the place first.

`--require` replaces every requirement of the task. The forms are `os:<name>`,
`tool:<name>`, `provider:<name>`, `harness:<name>`, or just the name. The
provider of the current workflow step always counts as one. Sacrum only checks
requirements in a project that
[enforces capabilities](#requiring-something-of-a-machine); elsewhere `requires`
says that they are not enforced.

### When a run cannot start

A queued run that Sacrum cannot start says why in `vtb place`, also before it has any
step. `vtb show` lists the same under **Waiting to start**, for the task and for its
children:

```text
VTB-12  Move the market processor to the new feed
  requested  automatic
  resolved   Omarchy
  run        queued
  runs at    nowhere yet
  waiting    its workspace is at Omarchy, but the run has to start at Mac
  expected   Mac
  next       Stop this run and start the task on its own at its assigned location, or move its workspace to the expected location first
  since      2027-01-02 11:30 UTC; Sacrum checks again only after an assignment changed or the task was run again
```

| Line | Meaning |
|---|---|
| `expected` | The location where the run has to start |
| `waits for` | A task that has to complete first, one line each |
| `next` | What Sacrum suggests |
| `since` | When Sacrum first came to this answer, and whether it checks again by itself |

Vertebrae only shows this. It never gives up a worktree, moves a workspace or restarts
a run for you. An older Sacrum does not record the reason; `waiting` then says so.

With `--json`, a placement with an active run has `active_run` (`id`, `status`,
`runs_at`, `wait`). The `kind` of `wait` is `none`, `queued` (nothing in its way),
`unexplained` (an older Sacrum) or `blocked`, which adds a `blocker` with `code`,
`category`, `expected`, `tasks`, `next_action`, `automatic_retry` and `since`. Branch on
the `category`, since codes are an open set. `vtb show --json` lists these placements
as `waiting`, or has a `waiting_error` when they could not be read.

In the GUI the reason stands under the task's properties, with links to the tasks it
waits for. A parent counts the children that cannot start and names the reason of each.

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
| `missing_execution_profile` | Cannot launch the steps in `blocking_steps` |
| `placement_policy_unmet` | Does not meet the [requirements](#requiring-something-of-a-machine) of the project or the ticket |
| `location_degraded` | Reports that something it offers is not working |
| `location_saturated` | Runs as many steps as its limit allows |
| `resources_unknown` | Has not lately reported the resources asked for |
| `insufficient_resources` | Has too little left of them |
| `dependency_inputs_unavailable` | Cannot read what a dependency of the task produced. See [Hand work from one machine to another](distributed-tickets.md#6-hand-work-from-one-machine-to-another) |

Each of the `blocking_steps` has the `workflow_name`, `step_name`, `provider`,
`harness` and `model` it needs, and a `problem`:

| `problem` | What to do at the location |
|---|---|
| `missing` | Add the provider to `config.toml`, with the harness that the step names |
| `unavailable` | Install the provider's CLI or agent, set its key, or sign in with it |
| `unknown` | Wait for the next check. If it stays, update the CLI or agent, or run it there to see why it does not answer |
| `stale` | Wait for the daemon's next report, or reconnect it |
| `operation_unsupported` | Choose another provider for the step. Only `typesafe` providers run structured inference, and they run nothing else |
| `model_unsupported` | Add the model to the provider's profile, or choose another for the step |

```text
  blocked    studio: cannot launch Ticket / Review: antigravity_wf through acp is not set up there
```

Changes to `config.toml` and sign-ins count within half a minute. See
[What a location can launch](../architecture.md#what-a-location-can-launch).

`excluded` lists the excluded locations. `candidates` is an estimate from the last
reports without limits or resources. Prefer `decisions`.

After a change, `results` has the `outcome` of each task: `saved`, `refused`
(with a `reason`), `not_sent` or `unconfirmed`.

In the GUI, the location under a task's properties opens the same choices for
the task, its open children and any task you add. Below it stands what keeps the task
from starting, also during a run whose remaining steps no location can launch.

## Requiring something of a machine

`vtb requirements` shows and changes what a project needs from a machine, and what
Sacrum enforces of it. `show` and a `set` without `--save` change nothing.

```bash
# What is required, and which machines meet it by their last reports
vtb requirements show vertebrae

# Declare a repository of the project, so that it can be required
vtb requirements repository declare vertebrae trade_gateway git@example.com:team/trade_gateway.git

# See what a change would mean, then run it again with --save
vtb requirements set vertebrae --enforce-capabilities on \
  --repository trade_gateway \
  --require "tool:rust >=1.85 <2" --require "service:docker or service:podman" \
  --resource memory_mib:8192

# What one ticket needs beyond its project
vtb requirements set --ticket VTB-3 --require os:macos --save
```

`--repository`, `--require` and `--resource` each replace everything of their kind
and leave the others as they are; `--no-repositories`, `--no-requirements` and
`--no-resources` clear one kind. Every requirement must be met, each by any one of
its alternatives. Only tools and services have versions: `>=` includes the version
and `<` does not.

### Enabling a location is not enforcing it

`vtb location enable` is only permission. What keeps work away from other machines
is what the project enforces:

| `--enforce-locations` | `--enforce-capabilities` | Where work may start |
|---|---|---|
| off | off | At any connected machine, even where the project is disabled or has no checkout |
| on | off | Only at enabled locations with a usable checkout; requirements are ignored |
| off or on | on | The same, and only on machines that meet every requirement |

### The preview

Each machine is compared with the change by what it last reported. Something that it
did not report, or not lately, counts as missing, as it does for Sacrum, and is named
in a warning apart from what it reported not to have. Limits and free resources are
only known to Sacrum, which decides again when a ticket starts. `show --ticket` adds
Sacrum's own decision for what is saved now. There is none for a project, as Sacrum
only decides about tickets.

Saving moves no work: a run that has started stays where it is. Requirements of a
ticket that is running cannot be changed. If the requirements of a project are saved
but what it enforces is not, the command says so and exits with 1; running it again
sends only what is left.

With `--json`, `show` returns `saved`, `repositories`, `preview` and, for a ticket,
`decisions`. `set` returns `saved` (whether anything was), `enforcement_error`,
`draft` and `preview`. A `preview` has what is `added` and `removed`, the `warnings`,
and for each of the `machines` whether it is `eligible`, its `obstacles`, and what is
`unmet` or `unreported`.

In the GUI, **Edit requirements…** in a project's details and **Machine
requirements…** under a ticket's properties open the same choices. Both show the
comparison before **Save**.
