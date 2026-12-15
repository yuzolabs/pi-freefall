"""Check offline that .github/workflows/actions.lock covers every workflow action."""

from pathlib import Path
import re
import unittest

import yaml


REPOSITORY_ROOT = Path(__file__).resolve().parents[2]
WORKFLOW_DIRECTORY = REPOSITORY_ROOT / ".github/workflows"
ACTIONS_LOCK = yaml.safe_load((WORKFLOW_DIRECTORY / "actions.lock").read_text())
WORKFLOWS = {
    f".github/workflows/{path.name}": yaml.safe_load(path.read_text())
    for path in sorted(WORKFLOW_DIRECTORY.iterdir())
    if path.suffix in {".yml", ".yaml"}
}
SECURITY_JOBS = WORKFLOWS[".github/workflows/security-scan.yml"]["jobs"]
MUTABLE_TAG_RULE = (
    "--exclude-rule=yaml.github-actions.security.github-actions-mutable-action-tag."
    "github-actions-mutable-action-tag"
)


def step_actions(workflow):
    """Return the remote actions referenced by the steps of a workflow."""
    return {
        step["uses"]
        for job in workflow["jobs"].values()
        for step in job.get("steps", [])
        if "uses" in step and not step["uses"].startswith(("./", "docker://"))
    }


class ActionsLockTests(unittest.TestCase):
    def test_every_workflow_is_onboarded_with_its_exact_actions(self):
        self.assertEqual(set(ACTIONS_LOCK["workflows"]), set(WORKFLOWS))
        for path, workflow in WORKFLOWS.items():
            with self.subTest(workflow=path):
                self.assertEqual(set(ACTIONS_LOCK["workflows"][path]), step_actions(workflow))

    def test_step_actions_use_release_references_resolved_by_the_lockfile(self):
        for path, workflow in WORKFLOWS.items():
            for action in step_actions(workflow):
                with self.subTest(workflow=path, action=action):
                    self.assertRegex(action, r"^[\w.-]+/[\w.-]+@(?:[\w-]+/)?v\d+\.\d+\.\d+$")

    def test_every_dependency_records_commit_and_repository_identity(self):
        locked = {action for actions in ACTIONS_LOCK["workflows"].values() for action in actions}
        self.assertLessEqual(locked, set(ACTIONS_LOCK["dependencies"]))
        for name, dependency in ACTIONS_LOCK["dependencies"].items():
            with self.subTest(dependency=name):
                self.assertRegex(dependency["commit"], r"^sha1-[0-9a-f]{40}$")
                self.assertIsInstance(dependency["owner_id"], int)
                self.assertIsInstance(dependency["repo_id"], int)
                if name in locked:
                    self.assertEqual(dependency["ref"], name.split("@", 1)[1])
                for transitive in dependency.get("uses", []):
                    self.assertIn(transitive, ACTIONS_LOCK["dependencies"])

    def test_reusable_workflow_calls_use_full_commit_shas(self):
        # The lockfile does not cover reusable workflow calls (jobs.<id>.uses).
        for path, workflow in WORKFLOWS.items():
            for job_name, job in workflow["jobs"].items():
                if "uses" in job and not job["uses"].startswith("./"):
                    with self.subTest(workflow=path, job=job_name):
                        self.assertRegex(job["uses"], r"@[0-9a-f]{40}$")

    def test_lockfile_job_verifies_the_lockfile_and_gates_dependency_updates(self):
        job = SECURITY_JOBS["lockfile"]
        self.assertEqual(job["permissions"], {"contents": "read"})
        actions = [step["uses"] for step in job["steps"] if "uses" in step]
        self.assertEqual(len(actions), 2)
        self.assertTrue(actions[0].startswith("actions/checkout@"))
        self.assertRegex(actions[1], r"^github/gh-actions-lock@verify/v\d+\.\d+\.\d+$")
        self.assertEqual(job["steps"][0]["with"]["persist-credentials"], False)
        self.assertIn("lockfile", SECURITY_JOBS["dependency-update-ci"]["needs"])

    def test_semgrep_excludes_only_the_lockfile_unaware_mutable_tag_rule(self):
        command = next(step["run"] for step in SECURITY_JOBS["semgrep"]["steps"] if "run" in step)
        self.assertEqual(re.findall(r"--exclude-rule=\S+", command), [MUTABLE_TAG_RULE])


if __name__ == "__main__":
    unittest.main()
