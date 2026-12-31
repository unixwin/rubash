prlimit --pid "$$" --core=1001:2053 || exit
ulimit -Hc soft
prlimit --core --raw --noheadings -o SOFT,HARD
