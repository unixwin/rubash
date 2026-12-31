{ ulimit -l 277; prlimit --memlock --raw --noheadings -o SOFT,HARD; } &
wait $!
prlimit --memlock --raw --noheadings -o SOFT,HARD
