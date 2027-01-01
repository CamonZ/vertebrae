# File references in chat

A file link in a chat reply opens the current file in the chat's **Files**
section. This also applies to links in old replies. To see a file as it was,
use a commit link, a review or the tool change in the transcript.

## What becomes a link

Only an explicit Markdown link to a local file that exists becomes a file link:

```markdown
[`load_settings`](crates/core/src/settings.rs#L42)
```

- Destinations are complete paths relative to the checkout, or absolute paths
  inside an eligible checkout. Lines and columns use `#L42`, `#L42C7`, `:42`
  or `:42:7`.
- Inline code, property names and version tags such as `v1.2.3` stay plain
  text. So do links to missing files, folders and paths outside the checkout.
- External and `vtb://` links keep their own behavior.

The instructions given to the chat model ask it to link the functions, types
and properties it discusses, with the symbol or a short description as the label.

## Which checkout opens

| Destination | Checkout |
|---|---|
| Relative path | The chat's current worktree. The project's main checkout only when the file is absent from the worktree |
| Absolute path | The checkout that contains it. There is no fallback |

An unreachable worktree or a failed read is not an absent file and never falls
back to main. `findFileCheckout` makes this decision for reply links,
working-tree diagrams and sent comments. The link's tooltip names the path and
says when the file is in the main checkout.

Files are checked again when the window regains focus, when the chat finishes a
turn and on each click. Opening a link reads the latest contents, except that a
file with unsaved edits keeps its draft. If a file from main is shown, Files says
so and offers **Show this chat’s worktree**.

Diagrams that cite a commit, GitHub links and review files still show their own
revision.

## Retired turn history

Earlier versions saved a copy of the worktree for each completed turn and opened
links at that turn. That history and the full-file discussions attached to it
are no longer recorded or shown. They are not moved to live files.

At startup the daemon removes what is left in the background:

- turn history annotations, in the annotation files and in the chat database
- `.records` folders beside the annotation files
- `refs/vertebrae/chat-history/` refs that a saved record names, and only while
  they still point at the recorded commit

Other annotations are kept byte for byte. If a repository cannot be opened, the
records naming its refs are kept and the next start tries again. Readers ignore
retired records, so old chats load normally before the cleanup has run.

Tool changes, current-file discussions and review snapshots are not part of this
history.
