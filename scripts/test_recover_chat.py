import json
from pathlib import Path
import tempfile
import unittest

from recover_chat import read, stage


class RecoveryTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        scope = "a" * 64
        (self.root / "chat-catalog-ownership.json").write_text(json.dumps({"lost": scope}))
        self.catalog = self.root / f"chat-catalog-{scope}.json"
        self.payload = {"deleted": True, "metadata": {"messageCount": 0, "harness": "codex"}}
        self.data = {
            "version": 3,
            "projects": {"p": {"chat:lost": {"remote": {"revision": 3, "payload": self.payload}}}},
            "history_exclusions": {"p": ["lost"]},
            "sidecars": {"p/lost": {"project_path": "/repo"}},
        }
        self.catalog.write_text(json.dumps(self.data))
        self.index = self.root / "local-chat-session-index.json"
        self.chat = {
            "id": "lost", "label": "New Chat", "status": "open", "projectPath": "/repo",
            "harness": "claude", "providerResumeId": "resume", "messageCount": 946,
            "association": {"ticketId": "ticket"}, "lifecycle": "idle", "activityStatus": "idle",
            "createdAt": "2026-01-01T00:00:00Z", "updatedAt": "2026-01-01T00:01:00Z",
            "titleUserMessageCount": 0,
        }
        self.index.write_text(json.dumps({"version": 1, "sessions": [self.chat]}))
        self.output = self.root / "staged.json"

    def test_stages_copy_without_changing_original_or_exclusions(self):
        new = stage(self.root, "p", "lost", self.output)
        self.assertNotEqual(new, "lost")
        self.assertEqual(read(self.output)["sessions"], [self.chat, dict(self.chat, id=new)])
        self.assertEqual(read(self.index)["sessions"], [self.chat])
        self.assertEqual(read(self.catalog), self.data)
        with self.assertRaises(FileExistsError):
            stage(self.root, "p", "lost", self.index)
        self.index.write_bytes(self.output.read_bytes())
        with self.assertRaisesRegex(ValueError, "already indexed"):
            stage(self.root, "p", "lost", self.root / "duplicate")

    def test_refuses_populated_deletion_or_wrong_project(self):
        self.payload["metadata"]["messageCount"] = 946
        self.catalog.write_text(json.dumps(self.data))
        with self.assertRaises(ValueError):
            stage(self.root, "p", "lost", self.output)
        self.payload["metadata"]["messageCount"] = 0
        self.catalog.write_text(json.dumps(self.data))
        self.index.write_text(json.dumps([dict(self.chat, projectPath="/other")]))
        with self.assertRaises(ValueError):
            stage(self.root, "p", "lost", self.output)
        self.assertFalse(self.output.exists())

    def test_backup_only_adds_the_selected_row(self):
        backup = self.root / "backup.json"
        backup.write_text(json.dumps([self.chat, {"id": "unrelated"}]))
        self.index.write_text(json.dumps({"version": 1, "sessions": [{"id": "current"}]}))
        new = stage(self.root, "p", "lost", self.output, source=backup)
        self.assertEqual(read(self.output)["sessions"], [{"id": "current"}, dict(self.chat, id=new)])
