# Locations

A location is an installation of Vertebrae whose daemon is enrolled in your
account. A project can be enabled at any number of locations, and a location can
have any number of projects. Each combination is switched on its own.

```bash
# Every location with the projects enabled there and their state
vtb location list

# Name the project by slug, name or ID and the location by name or ID
vtb location enable vertebrae studio
vtb location disable vertebrae studio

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

With `--json`, `list` returns `locations` (`id`, `daemon_id`, `name`) and
`projects` (`id`, `name`, `slug`, `locations`). A project's `locations` has a
`location_id` and `state` for each place it is enabled; anywhere else it is
disabled. `enable` and `disable` return `project_id`, `location_id` and
`enabled`.

Disabling never deletes files, and enabling never creates a checkout. Projects
that do not require locations in Sacrum can still run at one where they are
disabled. A Sacrum without project locations is reported as such.

The GUI has the same switches in the inspector of each daemon on the
[Daemons page](../gui-development.md#real-time-sync).
