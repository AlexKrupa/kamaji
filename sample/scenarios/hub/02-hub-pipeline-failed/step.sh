# A job that fails in its script makes the router ask the agent. The hub item stays open.
agent start hub
forge_state hub '{"status": ["pipeline-failed"]}'
event hub '{"kind": "trunk-failed", "number": null, "title": null,
  "url": "https://gitlab.example.com/sample/repo/-/pipelines/88", "actor": "",
  "detail": "pipeline 88 failed", "branch": "main", "ci": "88", "previous": "passed",
  "item": "trunk-failed:main", "jobs": ["unit-tests"],
  "failed": [{"id": 501, "name": "unit-tests", "failure_class": "script", "failure_reason": "script_failure"}]}'
