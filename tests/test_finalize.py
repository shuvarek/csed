import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))

import finalize


class ApprovalTests(unittest.TestCase):
    def setUp(self):
        self.sha = "a" * 64
        self.reviews = [
            {
                "state": "APPROVED",
                "user": {"login": "shuvarek"},
                "commit_id": self.sha,
            },
            {
                "state": "APPROVED",
                "user": {"login": "someone-else"},
                "commit_id": self.sha,
            },
            {
                "state": "APPROVED",
                "user": {"login": "shuvarek"},
                "commit_id": "b" * 64,
            },
            {
                "state": "CHANGES_REQUESTED",
                "user": {"login": "shuvarek"},
                "commit_id": self.sha,
            },
        ]

    def test_accepts_matching_approval(self):
        self.assertTrue(finalize.has_approval(self.reviews, "shuvarek", self.sha))

    def test_rejects_different_actor(self):
        self.assertFalse(finalize.has_approval([self.reviews[1]], "shuvarek", self.sha))

    def test_rejects_different_commit(self):
        self.assertFalse(finalize.has_approval([self.reviews[2]], "shuvarek", self.sha))

    def test_rejects_non_approved_state(self):
        self.assertFalse(finalize.has_approval([self.reviews[3]], "shuvarek", self.sha))


class RunTests(unittest.TestCase):
    def setUp(self):
        self.sha = "a" * 64
        self.runs = [
            {
                "id": 1,
                "name": "Rust",
                "head_sha": self.sha,
                "conclusion": "success",
                "created_at": "2026-01-01T00:00:00Z",
            },
            {
                "id": 2,
                "name": "Rust",
                "head_sha": self.sha,
                "conclusion": "success",
                "created_at": "2026-01-02T00:00:00Z",
            },
            {
                "id": 3,
                "name": "Rust",
                "head_sha": self.sha,
                "conclusion": "failure",
                "created_at": "2026-01-03T00:00:00Z",
            },
            {
                "id": 4,
                "name": "Rust",
                "head_sha": "b" * 64,
                "conclusion": "success",
                "created_at": "2026-01-04T00:00:00Z",
            },
            {
                "id": 5,
                "name": "Other",
                "head_sha": self.sha,
                "conclusion": "success",
                "created_at": "2026-01-05T00:00:00Z",
            },
        ]

    def test_selects_latest_successful_run_for_sha(self):
        self.assertEqual(finalize.successful_run(self.runs[:2], self.sha)["id"], 2)

    def test_rejects_later_failed_run(self):
        self.assertIsNone(finalize.successful_run(self.runs[:3], self.sha))

    def test_ignores_failed_and_unrelated_runs(self):
        self.assertIsNone(finalize.successful_run([self.runs[2], self.runs[3]], self.sha))

    def test_returns_none_without_successful_run(self):
        self.assertIsNone(finalize.successful_run([], self.sha))


if __name__ == "__main__":
    unittest.main()
