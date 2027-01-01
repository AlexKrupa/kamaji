# The notification of one group of event log lines of the daemon `kamaji`.
#
#   in:  an array of log lines: the events of one PR in one round, one `stopped` line, one
#        `start-failed` line, or one `submit-failed` line
#   out: {title, body, sound}, or nothing. An event with `route.notify` gives one notification for
#        the agent start of the hub, in place of the notification of the events. If the agent that
#        gets the events waits for the user, the body of the events says so.
#
# Pure: the followers of herdr and Rex do the reads and the notifications.

def capital: (.[0:1] | ascii_upcase) + .[1:];
def lower: (.[0:1] | ascii_downcase) + .[1:];

# "@<actor> <text>", or the text with a capital letter if the actor is empty.
def by($actor; $text): if $actor == "" then $text | capital else "@\($actor) \($text)" end;

def failed_jobs:
  if (.jobs // []) == [] then "CI failed" else "CI failed: \(.jobs | join(", "))" end;

# [long text, short text for a list] of one event.
def texts:
  (.actor // "") as $a
  | if .kind == "todo" then
      (if .detail == "review_requested" then by($a; "requested your review")
       elif .detail == "mentioned" then by($a; "mentioned you")
       elif .detail == "approval_required" then by($a; "requested your approval")
       elif $a == "" then .detail | gsub("_"; " ") | capital
       else "@\($a): \(.detail | gsub("_"; " "))" end) as $t | [$t, $t]
    elif .kind == "comment" then
      [by($a; "commented: \"\(.detail)\""), by($a; "commented")]
    elif .kind == "reaction" then by($a; "reacted \(.detail)") | [., .]
    elif .kind == "trunk-failed" or (.kind == "ci" and has("jobs")) then
      [failed_jobs, "CI failed"]
    elif .kind == "ci" then ["CI passed", "CI passed"]
    elif .kind == "approved" then by($a; "approved") | [., .]
    elif .kind == "unapproved" then by($a; "removed the approval") | [., .]
    elif .kind == "conflict" then ["Merge conflict", "merge conflict"]
    elif .kind == "no-ci" then ["CI needed", "CI needed"]
    elif .kind == "mergeable" then ["Ready to merge", "ready to merge"]
    elif .kind | IN("merged", "closed") then .kind | [capital, .]
    elif .kind | IN("draft", "ready") then by($a; "marked it as \(.kind)") | [., .]
    elif .kind | IN("title", "description", "labels") then by($a; "changed the \(.kind)") | [., .]
    elif .kind == "pushed" then ["New commits", "new commits"]
    elif .kind == "resolved" then by($a; "resolved your thread") | [., .]
    elif .kind == "scheduled" then "Route \(.route) at \(.detail)" | [., .]
    elif .kind == "pull-blocked" then ["Pull blocked: \(.detail)", "pull blocked"]
    else by($a; .detail) | [., (. | lower)] end;

def clean: gsub("'"; " ");

def group_sound: if any(.[]; .sound == "request") then "request" else "none" end;

if .[0].type == "stopped" then
  {title: (.[0].title // "Hub"), body: "Watch stopped: \(.[0].error)", sound: "request"}
elif .[0].type == "start-failed" then
  {title: .[0].title, body: "\(.[0].action | capital) agent did not start: \(.[0].error)",
   sound: "request"}
elif .[0].type == "submit-failed" then
  {title: "Prompt not submitted",
   body: (.[0].error + (if .[0].prompt_file then ". The prompt: \(.[0].prompt_file)" else "" end)),
   sound: "request"}
elif any(.[]; .route.notify == true) then
  (map(select(.route.notify == true))[0]) as $start
  | {title: ($start.event.title // $start.event.branch),
     body: "\($start.route.action | capital) agent started", sound: group_sound}
else
  map(select((.event.kind | IN("unaddressed", "own-comment", "opened") | not) and (.event.own != true)))
  | select(length > 0)
  | any(.[]; .agent_waits == true) as $waits
  | {title: (.[0].event.title // .[0].event.branch),
     body: ((if length == 1 then (.[0].event | texts[0])
       else map(.event | texts[1]) | join(", ") end)
       + (if $waits then " · agent waits for you" else "" end)),
     sound: (if $waits then "request" else group_sound end)}
end
| .title |= clean | .body |= clean
