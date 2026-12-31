(ulimit -n 139 && prlimit --nofile --raw --noheadings -o SOFT,HARD)
prlimit --nofile --raw --noheadings -o SOFT,HARD
