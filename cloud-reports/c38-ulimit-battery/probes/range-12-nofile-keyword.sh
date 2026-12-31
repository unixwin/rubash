prlimit --pid "$$" --nofile=80:251 || exit
ulimit -Sn unlimited && ulimit -Sn
prlimit --nofile --raw --noheadings -o SOFT,HARD
