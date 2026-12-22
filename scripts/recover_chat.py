"""Stage a replacement session index for one explicitly selected lost chat.

With Vertebrae quit, copy local-chat-session-index.json, chat-catalog-ownership.json
and the matching chat-catalog-<scope>.json to a private directory. Run

    python3 scripts/recover_chat.py COPY_DIR PROJECT_ID CHAT_ID OUTPUT

Use --source BACKUP_INDEX if the populated row was retired from the current
index. If the application has removed the empty index, create a file containing
{"version":1,"sessions":[]} in COPY_DIR as local-chat-session-index.json.
Keep the original files. After verifying the project, transcript and
account, install OUTPUT as local-chat-session-index.json while still quit,
then reopen under the same account. Normal catalog import claims the new ID.
Never install an old staged index over more recent edits. Provider transcripts
must still exist. Chat-ID-specific annotations are not copied.
"""

import argparse
import json
import os
from pathlib import Path
import re
import uuid


def read(path):
    return json.loads(path.read_text(encoding="utf-8"))


def rows(index):
    if isinstance(index, list):
        return index
    if index.get("version") != 1 or not isinstance(index.get("sessions"), list):
        raise ValueError("Unsupported session index")
    return index["sessions"]


def stage(directory, project, chat, output, source=None):
    scope = read(directory / "chat-catalog-ownership.json")[chat]
    if not re.fullmatch("[0-9a-f]{64}", scope):
        raise ValueError("Invalid catalog scope")
    catalog = read(directory / f"chat-catalog-{scope}.json")
    record = catalog["projects"][project]["chat:" + chat]
    payload = record["remote"]["payload"]
    metadata = payload["metadata"]
    if (catalog["version"] != 3 or record.get("conflicted") or record.get("desired") is not None
            or payload["deleted"] is not True or metadata["messageCount"] != 0
            or metadata.get("providerResumeId") or metadata.get("hasUserMessage") or payload.get("task_id")
            or chat not in catalog["history_exclusions"][project]):
        raise ValueError("Expected an excluded, empty deletion with no pending edit")

    path = directory / "local-chat-session-index.json"
    index = read(path)
    sessions = rows(index)
    candidates = [s for s in rows(read(source) if source else index) if s["id"] == chat]
    if len(candidates) != 1:
        raise ValueError("Expected one matching source row. Check --source and the chat ID.")
    original = candidates[0]
    project_path = catalog["sidecars"][f"{project}/{chat}"]["project_path"]
    resume = original.get("providerResumeId")
    if (not project_path or original["projectPath"] != project_path
            or original["harness"] not in ("claude", "codex")
            or not resume or not resume.strip() or original["messageCount"] <= 0
            or original["status"] != "open" or original.get("hasUserMessage") is False
            or any(original.get(k) for k in ("gate", "discussionBinding", "queuedMessages", "parentChatId"))):
        raise ValueError("Expected a populated, resumable standalone chat in the same project")

    def same_thread(row):
        return row.get("harness") == original["harness"] and row.get("providerResumeId") == resume

    if source and any(s["id"] == chat and s != original for s in sessions):
        raise ValueError("Backup conflicts with current index")
    if any(s["id"] != chat and same_thread(s) for s in sessions) or any(
        same_thread(r["remote"]["payload"].get("metadata") or {})
        for records in catalog["projects"].values() for key, r in records.items()
        if key.startswith("chat:")
    ):
        raise ValueError("Provider thread already indexed")
    new_id = f"chat-{uuid.uuid4()}"
    sessions.append(dict(original, id=new_id, activityStatus="idle", lifecycle="idle"))
    with os.fdopen(os.open(output, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), "w") as file:
        json.dump(index, file)
    return new_id


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("directory", type=Path)
    parser.add_argument("project")
    parser.add_argument("chat")
    parser.add_argument("output", type=Path)
    parser.add_argument("--source", type=Path)
    print("Staged new chat", stage(**vars(parser.parse_args())))
