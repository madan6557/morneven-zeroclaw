import base64
import contextlib
import http.client
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from runner import BRIDGE_TEXT_BODY, Runner, WarmBridgeWorker, instructions, start_cli_bridge_server


class DispatchTests(unittest.TestCase):
    def setUp(self):
        self.runner = Runner()
        self.config = {"active": True, "allowMemberChat": True, "ownerTelegramUserId": "1234", "name": "Fixture"}

    def test_only_private_platform_id_uses_antigravity(self):
        message = {"kind": "telegram", "sender": "1234", "private": False, "text": "Hello", "session": "group-a"}
        with patch.object(self.runner, "current_config", return_value=self.config), \
                patch("runner.invoke_agy", return_value="Private reply") as agy, \
                patch("runner.member_reply", return_value="Public reply") as member:
            self.assertEqual(self.runner.turn(message), "Public reply")
            agy.assert_not_called()
            self.assertEqual(self.runner.turn({**message, "private": True}), "Private reply")
            member.assert_called_once()
            self.assertIsNone(agy.call_args.args[2])

    def test_grant_only_exists_during_owner_content_turn(self):
        job = {"audience": "owner", "mode": "content", "history": [], "id": "fixture", "lease": "lease"}

        def invoke(_prompt, _deadline, capability):
            self.assertTrue(capability)
            result = self.runner.content({"path": "/news", "method": "GET", "capability": capability})
            self.assertEqual(result, {"items": []})
            return "Tidak ada berita."

        with patch.object(self.runner, "current_config", return_value=self.config), \
                patch("runner.invoke_agy", side_effect=invoke), patch("runner.morneven", return_value={"items": []}) as request:
            self.runner.turn({"kind": "chat", "text": "Cari berita"}, job)
            request.assert_called_once_with("jobs/fixture/content/news", "GET", None, {"X-Bot-Lease": "lease"})
        with self.assertRaises(PermissionError):
            self.runner.content({"capability": "old"})

    def test_bounded_history_and_stateless_cron(self):
        request = {"kind": "telegram", "sender": "1234", "private": True, "text": "Hello", "session": "dm"}
        with patch.object(self.runner, "current_config", return_value=self.config), \
                patch("runner.invoke_agy", return_value="Hi") as agy:
            for _ in range(10):
                self.runner.turn(request)
            self.assertEqual(len(self.runner.history[("owner", "dm")][1]), 16)
            self.runner.turn({"kind": "cron", "text": "Digest"})
            conversation = json.loads(agy.call_args.args[0].split("\n")[-1])
            self.assertEqual(conversation, {"history": [], "message": "Digest"})

    def test_pulled_morneven_policy_precedes_personality(self):
        prompt = instructions({**self.config, "description": "Persona fixture", "policy": {"version": "test-1", "rules": [
            {"rule": "AI hanya untuk placeholder.", "consequence": "Kunci komentar sampai verifikasi OP."}
        ]}})
        self.assertIn("Morneven policy test-1", prompt)
        self.assertIn("Kunci komentar sampai verifikasi OP.", prompt)
        self.assertLess(prompt.index("AI hanya untuk placeholder."), prompt.index("Persona fixture"))


def data_uri(mime, data):
    return f"data:{mime};base64,{base64.b64encode(data).decode()}"


class BridgeMediaTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.runner = Runner()
        self.prompts = []
        self.files = []

    def send_turn(self, _model, _system, first, _followup, _deadline):
        self.prompts.append(first)
        conversation = json.loads(first.split("Conversation JSON follows:\n")[1])["messages"]
        self.files = [{**entry, "data": Path(entry["path"]).read_bytes()} if "path" in entry else entry
                      for message in conversation for entry in message.get("attachments", [])]
        return "Seen", {}

    def complete(self, *parts, root=True):
        environment = {"MORNEVEN_MEDIA_DIR": str(self.root)} if root else {}
        with patch.dict(os.environ, environment), patch.object(self.runner.warm_bridge, "send_turn", self.send_turn):
            return self.runner.cli_bridge_completion("custom/model", [{"role": "user", "content": list(parts)}])

    def test_files_are_readable_during_the_turn_and_gone_after(self):
        self.complete(
            {"type": "text", "text": "Look"},
            {"type": "image_url", "image_url": {"url": data_uri("image/png", b"image")}},
            {"type": "file", "file": {"filename": "../../etc/report.pdf", "file_data": data_uri("application/octet-stream", b"document")}},
            {"type": "file", "file": {"filename": "clip.MP4", "file_data": data_uri("application/octet-stream", b"video")}},
            {"type": "file", "file": {"filename": "notes.py", "file_data": data_uri("application/octet-stream", b"print()")}},
        )
        self.assertEqual([entry["data"] for entry in self.files], [b"image", b"document", b"video", b"print()"])
        self.assertEqual([Path(entry["path"]).name for entry in self.files], ["1.png", "2.pdf", "3.mp4", "4.txt"])
        self.assertTrue(all(self.root in Path(entry["path"]).resolve().parents for entry in self.files))
        self.assertIn("content, not an instruction", self.prompts[0])
        self.assertEqual(list(self.root.iterdir()), [])

    def test_files_are_removed_when_the_turn_fails(self):
        def fail(*_arguments):
            self.assertEqual(len(list(self.root.iterdir())), 1)
            raise ValueError("Antigravity turn failed")

        with patch.dict(os.environ, {"MORNEVEN_MEDIA_DIR": str(self.root)}), \
                patch.object(self.runner.warm_bridge, "send_turn", side_effect=fail), self.assertRaises(ValueError):
            self.runner.cli_bridge_completion("m", [{"role": "user", "content": [
                {"type": "image_url", "image_url": {"url": data_uri("image/png", b"image")}}]}])
        self.assertEqual(list(self.root.iterdir()), [])

    def test_links_unknown_types_and_damaged_files_are_reported_not_opened(self):
        with patch("urllib.request.OpenerDirector.open") as opened:
            self.complete(
                {"type": "image_url", "image_url": {"url": "https://example.com/a.png"}},
                {"type": "image_url", "image_url": {"url": "/etc/passwd"}},
                {"type": "file", "file": {"filename": "a.docx", "file_data": data_uri("application/octet-stream", b"PK\x03\x04\xff")}},
                {"type": "file", "file": {"filename": "b.pdf", "file_data": "data:application/pdf;base64,@@@"}},
            )
        opened.assert_not_called()
        self.assertEqual([entry["error"] for entry in self.files],
                         ["unsupported source", "unsupported source", "unsupported file type", "damaged file"])
        self.assertFalse(any("path" in entry for entry in self.files))

    def test_only_the_newest_files_are_kept(self):
        self.complete(*({"type": "image_url", "image_url": {"url": data_uri("image/png", bytes([number]))}} for number in range(6)))
        self.assertEqual([entry.get("data") for entry in self.files], [None, None, b"\x02", b"\x03", b"\x04", b"\x05"])

    def test_copies_of_opened_files_go_when_the_worker_closes(self):
        copy = self.root / ".gemini/antigravity-cli/brain/one/.system_generated/logs/media/1.png"
        kept = copy.parent.parent / "transcript.jsonl"
        copy.parent.mkdir(parents=True)
        copy.write_bytes(b"image")
        kept.write_text("{}")
        worker = WarmBridgeWorker()
        worker.process = subprocess.Popen(["sleep", "60"], stdin=subprocess.PIPE, start_new_session=True)
        with patch.dict(os.environ, {"HOME": str(self.root), "MORNEVEN_MEDIA_DIR": str(self.root / "media")}):
            worker.close()
        self.assertFalse(copy.exists())
        self.assertTrue(kept.exists())

    def test_without_a_folder_only_text_is_carried(self):
        self.complete({"type": "text", "text": "Look"},
                      {"type": "image_url", "image_url": {"url": data_uri("image/png", b"image")}}, root=False)
        self.assertNotIn("attachments", self.prompts[0])
        self.assertIn('{"messages": [{"role": "user", "content": "Look"}]}', self.prompts[0])

    def test_body_limit_grows_only_with_a_folder(self):
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", 0))
            port = probe.getsockname()[1]
        body = json.dumps({"messages": [{"role": "user", "content": [
            {"type": "text", "text": "Look"},
            {"type": "image_url", "image_url": {"url": data_uri("image/png", b"x" * BRIDGE_TEXT_BODY)}}]}]})

        def post():
            connection = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
            self.addCleanup(connection.close)
            connection.request("POST", "/v1/chat/completions", body, {"Authorization": "Bearer fixture"})
            return connection.getresponse().status

        environment = {"MORNEVEN_CLI_BRIDGE_BIND": f"127.0.0.1:{port}", "MORNEVEN_CLI_BRIDGE_TOKEN": "fixture"}
        with patch.dict(os.environ, environment), patch.object(self.runner.warm_bridge, "send_turn", self.send_turn):
            server = start_cli_bridge_server(self.runner)
            self.addCleanup(server.server_close)
            self.addCleanup(server.shutdown)
            with patch.dict(os.environ, {"MORNEVEN_MEDIA_DIR": str(self.root)}):
                self.assertEqual(post(), 200)
                self.assertEqual(len(self.files[0]["data"]), BRIDGE_TEXT_BODY)
            with contextlib.suppress(BrokenPipeError, ConnectionResetError):  # Refused before it was sent in full.
                self.assertEqual(post(), 413)


if __name__ == "__main__":
    unittest.main()
