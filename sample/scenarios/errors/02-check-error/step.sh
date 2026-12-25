open_branch
agent start branch
check_fail branch 5 "kamaji: HTTP 500"
wait_until "the watch of the branch ends" watch_gone branch
