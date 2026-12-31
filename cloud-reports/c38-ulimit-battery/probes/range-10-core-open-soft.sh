prlimit --pid "$$" --core=:0 || exit
ulimit -Sc
ulimit -Hc
prlimit --core --raw --noheadings -o SOFT,HARD
