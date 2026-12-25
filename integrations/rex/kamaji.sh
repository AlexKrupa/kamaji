#!/usr/bin/env bash
# Usage: kamaji.sh
# The Rex watch pane. Follows the daemon `kamaji` and prints an OSC 9 notification for each
# event, `stopped`, `start-failed`, and `submit-failed` line of its log, with the notification rules
# that the herdr `kamaji` plugin also uses. Rex shows OSC 9 as a macOS notification. The pane also prints each
# notification as a plain line. When the daemon closes the socket, the pane connects again and gets
# the log lines after the last one that it read.
set -u

notify_dir=$(dirname "$0")/../../lib/notify
kamaji=${KAMAJI:-$HOME/.local/bin/kamaji}

show() {
  local note title body
  note=$(jq -c -f "$notify_dir/notify.jq" <<<"$1") || return 0
  [[ -n $note ]] || return 0
  title=$(jq -r .title <<<"$note")
  body=$(jq -r .body <<<"$note")
  printf '%s %s: %s\n' "$(date +%H:%M)" "$title" "$body"
  # Control characters would end the sequence.
  printf '\e]9;%s\a' "${title//[[:cntrl:]]/ }: ${body//[[:cntrl:]]/ }"
}

last_id=''
while :; do
  args=(follow)
  if [[ -n $last_id ]]; then args+=(--after "$last_id"); fi
  while IFS= read -r line; do
    case $(jq -r '.type // empty' <<<"$line" 2>/dev/null) in
      # The newest log id when the pane connects for the first time.
      sidebar) [[ -n $last_id ]] || last_id=$(jq -r '.last_id // empty' <<<"$line") ;;
      event | stopped | start-failed | submit-failed) show "[$line]" ;;
    esac
    id=$(jq -r '.id // empty' <<<"$line" 2>/dev/null)
    if [[ -n $id ]]; then last_id=$id; fi
  done < <("$kamaji" "${args[@]}" 2>/dev/null)
  sleep 1
done
