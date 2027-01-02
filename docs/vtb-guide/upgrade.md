# Upgrades

`vtb upgrade` updates Vertebrae on this computer. The local daemon looks for
releases and installs them, and these commands ask it. They need the daemon, but
neither a project, nor Sacrum, nor the Desktop app.

```bash
# The installed release, what is newer, and how the last update went
vtb upgrade status

# Look for a newer release now. The daemon also looks every 15 minutes
vtb upgrade check

# Install the newest release and wait until it runs
vtb upgrade install

# The daemon's answer as JSON
vtb upgrade status --json
```

`install` downloads the release, then waits until no chat or workflow step runs.
It prints each stage to standard error, keeps waiting while the daemon restarts,
and ends with the version that then runs. An open Desktop app keeps running
meanwhile and [restarts last](../update-recovery.md#restarting-the-app).

Stopping the command does not stop the update. Run it again to follow the same
update, also when it was started in the app. A second one is never installed
beside it.

The exit status is 0 when the newest release is installed. It is 1 when the
update failed, was rolled back, or
[was held](../update-recovery.md#going-back), when the release server could not
be reached, and when this installation cannot update itself.

`vtb update` is something else: it changes a [task](tasks.md).
