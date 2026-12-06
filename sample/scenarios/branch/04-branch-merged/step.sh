# The push to main makes the daemon fast-forward the main worktree.
git -C "$SAMPLE_ROOT/repo-branch" push -q origin HEAD:main
forge_state branch '{"status": []}'
event branch '{"kind": "merged", "number": 5, "title": "Add feature",
  "url": "https://gitlab.example.com/sample/repo/-/merge_requests/5", "actor": "anna",
  "detail": "merged", "branch": "feature"}'
