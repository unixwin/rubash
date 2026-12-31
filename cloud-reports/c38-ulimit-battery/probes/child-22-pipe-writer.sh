{ ulimit -f 34; prlimit --fsize --raw --noheadings -o SOFT,HARD; } | cat
prlimit --fsize --raw --noheadings -o SOFT,HARD
