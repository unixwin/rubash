prlimit --pid "$$" --msgqueue=257:257 || exit
ulimit -Sq 1 && ulimit -Sq unlimited && ulimit -q
prlimit --msgqueue --raw --noheadings -o SOFT,HARD
