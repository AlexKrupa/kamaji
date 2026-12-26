# The router runs only for a live hub agent. Runner failures get retries and no agent start.
unit_tests() { # unit_tests <id> <status> <failure class>
  jq -nc --argjson id "$1" --arg status "$2" --arg class "$3" '{id: $id, name: "unit-tests",
    status: $status, failure_class: $class, url: "https://gitlab.example.com/sample/repo/-/jobs/\($id)"}'
}
retry 601 "$(unit_tests 602 pending unknown)"
job 602 "$(unit_tests 602 running unknown)" "$(unit_tests 602 failed runner)"
retry 602 "$(unit_tests 603 pending unknown)"
job 603 "$(unit_tests 603 passed unknown)"
event hub '{"kind": "trunk-failed", "number": null, "title": null,
  "url": "https://gitlab.example.com/sample/repo/-/pipelines/92", "actor": "",
  "detail": "pipeline 92 failed", "branch": "main", "ci": "92", "previous": "passed",
  "item": "trunk-failed:main", "jobs": ["unit-tests"],
  "failed": [{"id": 601, "name": "unit-tests", "failure_class": "runner", "failure_reason": "runner_system_failure"}]}'
settle
wait_until "the retried job passes" grep -q "passed after retry" "$SAMPLE_STATE/kamaji/items/repo.rows"
if grep -q start_agent "$SAMPLE_STATE/workspaces/calls" 2>/dev/null; then
  echo "an agent started for a runner failure" >&2
  exit 1
fi
