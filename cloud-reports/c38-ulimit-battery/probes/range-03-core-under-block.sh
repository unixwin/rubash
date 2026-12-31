prlimit --pid "$$" --core=511:513 || exit
ulimit -Sc
ulimit -Hc
set -o posix
ulimit -Sc
ulimit -Hc
prlimit --core --raw --noheadings -o SOFT,HARD
