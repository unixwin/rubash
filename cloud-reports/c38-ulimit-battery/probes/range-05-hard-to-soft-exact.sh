prlimit --pid "$$" --fsize=37:4001 || exit
ulimit -Sf hard
prlimit --fsize --raw --noheadings -o SOFT,HARD
