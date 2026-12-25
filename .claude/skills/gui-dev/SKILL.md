---
name: gui-dev
description: Use the standalone cua-driver CLI to verify native Vertebrae GUI changes, including when multiple worktree builds are running.
---

# /gui-dev

Follow the [native macOS GUI guide](../../../docs/gui-development.md#run-the-native-macos-gui-from-a-worktree)
for launcher setup, isolated test data, and shutdown.

1. [Select the worktree window](../../../docs/gui-development.md#select-the-worktree-window).
   Run `scripts/gui_cua.py windows` and `scripts/gui_cua.py state` from the assigned checkout.
   Never assume the frontmost Vertebrae window belongs to this task.
2. [Exercise the change](../../../docs/gui-development.md#exercise-the-change)
   with `scripts/gui_cua.py` (the `cua-driver` wrapper). Capture the initial state, perform the requested interaction,
   and inspect the result. Recheck the target after a rebuild.
3. Run the [GUI checks](../../../docs/testing.md#native-macos-gui-verification)
   and report what you observed. If the window cannot be targeted reliably,
   use manual verification or explicitly mark the interaction pending.

Run `scripts/gui_cua.py end` when done. Only shut down instances you launched for this task.
