# A PR of the user with no worktree in the hub state makes the daemon check the own target.
agent start hub
forge_state hub '{"status": [], "own_prs": [{"number": 9}]}'
settle
event own '{"kind": "comment", "number": 9, "title": "Fix the login timeout",
  "url": "https://gitlab.example.com/sample/repo/-/merge_requests/9#note_41", "actor": "bob",
  "detail": "Looks good, one question.", "branch": "fix-login", "item": "thread:d41"}'
