import json
import os
import subprocess
from typing import Any


def api(endpoint: str) -> Any:
    result = subprocess.run(
        ["gh", "api", endpoint],
        check=True,
        capture_output=True,
        text=True,
    )
    return json.loads(result.stdout)


def has_approval(reviews: list[dict], actor: str, sha: str) -> bool:
    return any(
        review.get("state") == "APPROVED"
        and review.get("user", {}).get("login") == actor
        and review.get("commit_id") == sha
        for review in reviews
    )


def successful_run(runs: list[dict], sha: str) -> dict | None:
    candidates = [
        run
        for run in runs
        if run.get("head_sha") == sha and run.get("name") == "Rust"
    ]
    if not candidates:
        return None
    latest = max(candidates, key=lambda run: run.get("created_at", ""))
    return latest if latest.get("conclusion") == "success" else None


def write_output(name: str, value: str) -> None:
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as output:
        output.write(f"{name}={value}\n")


def main() -> None:
    event_name = os.environ["GITHUB_EVENT_NAME"]
    repo = os.environ["GITHUB_REPOSITORY"]
    actor = os.environ["GITHUB_REPOSITORY_OWNER"]

    if event_name == "pull_request_review":
        pr = json.loads(os.environ["PR_PAYLOAD"])
        review = json.loads(os.environ["REVIEW_PAYLOAD"])
        head_sha = pr["head"]["sha"]
        if (
            review.get("state") != "APPROVED"
            or review.get("user", {}).get("login") != actor
            or review.get("commit_id") != head_sha
        ):
            print("Skipping: approval does not match the current PR head")
            return
        runs = api(
            f"repos/{repo}/actions/runs?head_sha={head_sha}&event=pull_request&status=completed&per_page=20"
        ).get("workflow_runs", [])
        run = successful_run(runs, head_sha)
        if run is None:
            print("Skipping: no successful CI run for this commit yet")
            return
    elif event_name == "workflow_run":
        run = json.loads(os.environ["WORKFLOW_RUN_PAYLOAD"])
        if run.get("conclusion") != "success":
            print("Skipping: CI did not succeed")
            return
        pull_requests = run.get("pull_requests") or []
        if not pull_requests:
            print("Skipping: workflow run is not associated with a pull request")
            return
        pr_number = pull_requests[0]["number"]
        head_sha = run["head_sha"]
        reviews = api(f"repos/{repo}/pulls/{pr_number}/reviews?per_page=100")
        if not has_approval(reviews, actor, head_sha):
            print("Skipping: no matching approval for this commit")
            return
    else:
        print(f"Skipping: unsupported event {event_name}")
        return

    run_id = str(run["id"])
    final_name = f"csed-executables-{head_sha}"
    artifacts = api(f"repos/{repo}/actions/artifacts?per_page=100").get("artifacts", [])
    if any(
        item.get("name") == final_name and not item.get("expired", False)
        for item in artifacts
    ):
        print("Skipping: final artifact already exists")
        return

    preview_name = f"csed-executables-preview-{head_sha}"
    run_artifacts = api(
        f"repos/{repo}/actions/runs/{run_id}/artifacts?per_page=100"
    ).get("artifacts", [])
    if not any(
        item.get("name") == preview_name and not item.get("expired", False)
        for item in run_artifacts
    ):
        print("Skipping: preview artifact not found")
        return

    write_output("run_id", run_id)
    write_output("preview_name", preview_name)
    write_output("final_name", final_name)
    write_output("head_sha", head_sha)
    print(f"Prepared finalization for {head_sha}")


if __name__ == "__main__":
    main()
