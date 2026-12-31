paste -d/ <(for a in L M; do echo "$a"; done) <(i=2; while ((i)); do echo "$((i--))"; done)
