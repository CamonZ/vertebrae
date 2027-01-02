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

Two variables of the Sacrum server matter. Restart it after a change.

| Variable | Default | When off |
|---|---|---|
| `SACRUM_DISTRIBUTED_TICKETS` | `true`; older releases had it off | All tickets below a started epic run at the epic's location |
| `SACRUM_WORKSPACE_READS` | off | **View work** cannot read from other locations |

To introduce this on a server that is in use, follow
[Rolling out and back](#rolling-out-and-back).

Each run tree keeps the setting it was started with, so start the epic after the
change. Only tickets directly under the epic are placed on their own. Tasks below a
ticket run on the ticket's machine, but not in its worktree: a task without a worktree
of its own works in the project's checkout.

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
off by default. Turn them on once both locations are `ready`:

```bash
vtb requirements set vertebrae --enforce-locations on --enforce-capabilities on         # preview
vtb requirements set vertebrae --enforce-locations on --enforce-capabilities on --save
```

| Setting | Effect |
|---|---|
| `--enforce-locations` | Work only goes to a location where the project is enabled and a usable checkout was reported in the last five minutes |
| `--enforce-capabilities` | Sacrum also checks the requirements of a ticket and the health and limit of the location |

If a machine has only some of the project's repositories, declare them and say which
tickets need which. A missing repository keeps away only the tickets that need it:

```bash
vtb requirements repository declare vertebrae trade_gateway git@example.com:team/trade_gateway.git
vtb requirements set --ticket VTB-3 --repository trade_gateway --save
```

[Requiring something of a machine](locations.md#requiring-something-of-a-machine) has
the other requirements, such as `os:linux`.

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

## 6. Hand work from one machine to another

A ticket that depends on another one (`vtb depend VTB-5 --on VTB-3`) waits until that
one is complete, and then starts only on a machine that can read its work. Tickets
that do not depend on it go on meanwhile.

Vertebrae and Sacrum never commit, push or fetch for you. As long as nothing is
published, the work can be read only on the machine that did it. Leave the dependent
ticket unpinned or pin it there, and it starts without further steps. To let it start on
another machine:

1. Commit the work and push it from the machine that did it.
2. Publish the commits that together contain it, as full IDs, on the ticket that was
   completed. A later run of that ticket clears them.
3. Fetch them on the machine of the dependent ticket. A checkout is not necessary.
   Its daemon finds them within half a minute.

`vtb` has no command for the second step. Send this to `<sacrum-url>/graphql` with the
account token as bearer token:

```graphql
mutation {
  setTaskPublishedRevisions(taskId: "<VTB-3 uuid>", revisions: ["<full commit id>"]) { id }
}
```

Being able to read a commit does not put it in the ticket's worktree. The ticket's own
steps have to merge it or start from it.

If a ticket depends on several others, one machine must be able to read the work of all
of them.

Not every dependency is about source code. This changes what one needs:

```graphql
mutation {
  setTaskDependencyInput(taskId: "<VTB-5 uuid>", dependsOnId: "<VTB-3 uuid>", input: CONTROL) { input }
}
```

| `input` | The dependent ticket starts |
|---|---|
| `SOURCE`, the default within a project | Where the work can be read |
| `ARTIFACT`, with `artifactName: "report"` | Anywhere, once an artifact of that name is attached to the other ticket |
| `CONTROL`, the default between projects | Anywhere, once the other ticket is complete |

## 7. Observe remote work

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
| `unpublished work (on location …)` | The ticket depends on work that is only on that machine. Bring the machine online and remove the pin that keeps the ticket elsewhere, or [publish the work](#6-hand-work-from-one-machine-to-another) |
| `revision:… (missing)` | The commit was published but is not on this machine. Fetch it in the project's checkout. In a folder of several repositories, the daemon looks only at the clone of the project's origin and those of declared repositories, and ignores an origin that is cloned twice |
| `revision:… (not reported)` | This machine's daemon is too old to report commits, or has only just connected. Wait half a minute, then update it. Until then, an old daemon proves a commit only by having it checked out |
| `revision:… (stale)` | The daemon could not look for commits lately. Its log says why |
| `artifact:… (missing)` | Attach an artifact of that name to the ticket it depends on |
| `repository:… (absent)` | The machine has no clone of that repository. Clone it into the project's folder; it is found within a minute or so. Otherwise use another machine |
| `vtb place --at` does not know the machine | It was enrolled without a location. [Register it again](../SACRUM_CONFIG.md#enroll-with-an-account-token) with `--replace-existing`, or enroll it with `--bind-location` |
| `offline` | The pinned location is not connected. A ticket started with its epic waits for it and never runs elsewhere. Start `vtb-daemon` there, or pin the ticket to another location |
| `its checkout is not usable`, `the last report of its checkout is too old` | Check the project's ID and path with `vtb checkout list` on that machine. A report is sent on connecting and every 30 seconds |
| `does not have tool:xcode` | The location cannot do this build, for example Xcode on Linux. Install the tool, place the ticket elsewhere or [change its requirements](locations.md#choosing-where-tasks-run) |
| `this project does not enforce requirements` | `requireCapabilities` is off for the project |
| `runs as many steps as its limit allows` | The ticket stays queued and starts when a step there ends |
| `refused: the task has a worktree elsewhere` | The ticket already ran at another location. See [Existing worktrees](locations.md#existing-worktrees) |
| **View work** says that the location is offline | Bring it online and choose **Try again**. The run's log stays readable meanwhile |

## Rolling out and back

Update in this order, so that a ticket never starts without the work it needs:

1. Keep `SACRUM_DISTRIBUTED_TICKETS=false` while any Sacrum worker is older than
   dependency inputs. Such a worker starts a dependent ticket on any machine.
2. Update all Sacrum workers, then the daemons, one machine at a time. Older and newer
   daemons work side by side.
3. Run the [fleet check](../testing.md#mac-and-linux-fleet) with the daemons you deploy.
   Do not go on if it fails.
4. Review tickets that depend on each other across machines, and declare those that only
   need the order as `CONTROL`.
5. Remove the variable or set it to `true`, and restart all workers.
6. Enable the project at each location, and only then
   [enforce](#4-enforce-checkouts-and-requirements) it. The preview names the machines
   that would be left out.

| Older part | What happens |
|---|---|
| Daemon | Gets work as before. It proves a published commit only by having it checked out. If a ticket needs the work of two others, publish one commit that contains both on each of them |
| Sacrum | A newer daemon notices that it asks for no commits, and reports none |
| Projects with one repository | Nothing changes, and nothing has to be declared |

To go back, take the steps that are needed, in this order:

- To stop enforcing, use `vtb requirements set <project> --enforce-locations off
  --enforce-capabilities off --save`. What is declared stays saved.
- To keep new epics on one machine, set `SACRUM_DISTRIBUTED_TICKETS=false` and restart all
  workers. Removing the variable does not turn it off. Runs that have started stay
  distributed until they end.
- To install an older Sacrum, do that first and wait until those runs have ended. Sacrum's
  `docs/client-taskrun-contract.md`, "Distributed tickets", has the command that checks it.
- A daemon can be replaced by an older one at any time. Tickets that wait for a commit then
  need it checked out.

## Repeat the check

Two acceptance suites run this setup in Docker, with a provider mock and separate
homes and checkouts for the installations. See
[Distributed tickets](../testing.md#distributed-tickets). The
[fleet check](../testing.md#mac-and-linux-fleet) does so with a real Mac. To try it by hand with
two Linux machines and the macOS app, start the
[integration lab](../testing.md#integration-lab). On it,
[Observer absence](../testing.md#observer-absence) repeats this example with the app
closed while the tickets run.
