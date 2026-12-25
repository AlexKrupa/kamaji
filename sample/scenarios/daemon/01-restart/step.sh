# A new binary makes the daemon call exec with the same PID, and the waiting client connects again.
open_branch
agent start branch
pid=$(cat "$SAMPLE_STATE/kamaji/daemon.pid")
starts() { grep -c "daemon start $pid\$" "$SAMPLE_STATE/kamaji/kamaji.log"; }
before=$(starts)
"$sample_dir/sample" start >/dev/null
restarted() { [ "$(starts)" -gt "$before" ]; }
wait_until "a new daemon start line with PID $pid" restarted
wait_until "the watch of the branch is live again" agent_live branch
