# Tickets on Two Installations

This guide sets up a desktop and a headless machine that share one project, splits
the tickets of an epic between them, and follows the remote ones from the desktop.
The commands are described in [Locations](locations.md).

The example has six tickets. `VTB-1`, `VTB-2` and `VTB-5` run on the desktop,
`studio`; `VTB-3`, `VTB-4` and `VTB-6` run on the headless machine, `builder`.

## What runs where

- Sacrum holds the tickets, runs, logs and artifacts. Both installations connect
  to it and never to each other.
- Each installation has its own checkout. Worktrees, commits and saved
  conversations stay where the ticket ran. To combine the work, push the branches
  from each machine.
- A ticket belongs to the location of its first run and does not move by itself.

## 1. Prepare Sacrum

Set these on the Sacrum server and restart it. Both are off by default.

| Variable | Without it |
|---|---|
| `SACRUM_DISTRIBUTED_TICKETS=true` | All tickets below a started epic run at the epic's location |
| `SACRUM_WORKSPACE_READS=true` | **View work** cannot read from other locations |

Each run tree keeps the setting it was started with, so start the epic after the
change. Only tickets directly under the epic are placed on their own. Tasks below a
ticket run where the ticket runs.

## 2. Enroll both machines

The desktop app enrolls its own machine during setup. On the headless machine,
[install the tools without the GUI](../SACRUM_CONFIG.md#install-without-the-gui) and
enroll in one of two ways:

- [With an account token](../SACRUM_CONFIG.md#enroll-with-an-account-token):
  `vtb-daemon register --computer "$(hostname)"`.
- [With a one-time credential](../SACRUM_CONFIG.md#enroll-with-a-one-time-credential)
  from the desktop's Daemons page, which keeps the account token off the machine.
  Include `--bind-location`; without it the machine cannot be given tickets.

Install the tools, harnesses and provider credentials that the steps need on each
machine. They are not shared.

## 3. Associate the project

Clone the repository on the headless machine and register it as the user that runs
the daemon, with the same project ID as on the desktop:

```bash
vtb checkout add vertebrae <project-uuid> /srv/vertebrae
```

If the project has several repositories, register
[the folder around them](../SACRUM_CONFIG.md#projects-with-several-repositories) instead. Not
all of them have to be on each machine.

If the machine has the account token, `vtb init` in the clone does the same. It
finds the project by the folder's name, so the folder must be named like the
project's slug; otherwise it creates a new project.

Restart the `vtb-daemon` service there, then enable the project at both locations from the
desktop, and wait until both are `ready`:

```bash
vtb location enable vertebrae studio
vtb location enable vertebrae builder
vtb location list
```

## 4. Enforce checkouts and requirements

Two project settings make Sacrum check a location before it gives it work. They are
off by default, and Vertebrae has no command for them. Turn them on once both
locations are `ready`:

| Setting | Effect |
|---|---|
| `requireLocations` | Work only goes to a location where the project is enabled and a usable checkout was reported in the last five minutes |
| `requireCapabilities` | Sacrum also checks the requirements of a ticket and the health and limit of the location |

Send this mutation to `<sacrum-url>/graphql` with the account token as bearer token:

```graphql
mutation {
  updateProject(id: "<project-uuid>", requireLocations: true, requireCapabilities: true) {
    id
  }
}
```

Set how many steps each machine runs at once under **Max concurrency** in its
inspector on the Daemons page. The limits are separate: a full desktop does not
hold back the headless machine.

## 5. Place the tickets and start

```bash
vtb place VTB-1 VTB-2 VTB-5 --at studio
vtb place VTB-3 VTB-4 VTB-6 --at builder

# Shows where each ticket may start and what stands in the way
vtb place VTB-1 VTB-2 VTB-3 VTB-4 VTB-5 VTB-6

vtb start-taskrun <epic>
```

The epic needs a workflow with a `wait_children` step, and each ticket a workflow of
its own. Tickets over a machine's limit wait and start when a step there ends.

No ticket gets a worktree unless its workflow asks for one. For tickets that must not
share files, let an `execute` step at the start of their workflow call
`vtb::workspaces::prepare(#{})`. Later steps run in the new worktree. See
[Preparing a workspace](../agent-context/workflows/steps/execute/host-workspaces.md).

## 6. Observe remote work

Runs do not depend on the desktop app. Close it while `builder` works, and the run
goes on. After reopening, the run's pane shows the whole log and names the location
it ran at. The desktop needs no checkout of the project for this.

**View work** in the pane shows the changes in the ticket's worktree and its saved
conversations, read from `builder`, which must be online. See
[Work at other locations](../gui-development.md#work-at-other-locations).

## Troubleshooting

`vtb place <ticket>` lists what blocks a ticket at each location, and
`vtb location explain <project>` what keeps a project from being available there.

| What you see | Cause and remedy |
|---|---|
| All tickets run at one location | `SACRUM_DISTRIBUTED_TICKETS` was off when the epic was started. Turn it on and start a new run |
| `vtb place --at` does not know the machine | It was enrolled without a location. [Register it again](../SACRUM_CONFIG.md#enroll-with-an-account-token) with `--replace-existing`, or enroll it with `--bind-location` |
| `offline` | The pinned location is not connected. A ticket started with its epic waits for it and never runs elsewhere. Start `vtb-daemon` there, or pin the ticket to another location |
| `its checkout is not usable`, `the last report of its checkout is too old` | Check the project's ID and path with `vtb checkout list` on that machine. A report is sent on connecting and every 30 seconds |
| `does not have tool:xcode` | The location cannot do this build, for example Xcode on Linux. Install the tool, place the ticket elsewhere or [change its requirements](locations.md#choosing-where-tasks-run) |
| `this project does not enforce requirements` | `requireCapabilities` is off for the project |
| `runs as many steps as its limit allows` | The ticket stays queued and starts when a step there ends |
| `refused: the task has a worktree elsewhere` | The ticket already ran at another location. See [Existing worktrees](locations.md#existing-worktrees) |
| **View work** says that the location is offline | Bring it online and choose **Try again**. The run's log stays readable meanwhile |

## Repeat the check

Two acceptance suites run this setup in Docker, with a provider mock and separate
homes and checkouts for the installations. See
[Distributed tickets](../testing.md#distributed-tickets). To try it by hand with
two Linux machines and the macOS app, start the
[integration lab](../testing.md#integration-lab). On it,
[Observer absence](../testing.md#observer-absence) repeats this example with the app
closed while the tickets run.
