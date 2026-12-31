echo 403 | { read n; ulimit -n "$n" && prlimit --nofile --raw --noheadings -o SOFT,HARD; }
prlimit --nofile --raw --noheadings -o SOFT,HARD
