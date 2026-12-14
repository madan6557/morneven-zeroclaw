import json
import unittest
from unittest.mock import patch

from runner import Runner, instructions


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


if __name__ == "__main__":
    unittest.main()
