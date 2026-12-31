prlimit --pid "$$" --rttime=0:217 || exit
ulimit -SR && ulimit -SR hard && ulimit -SR
prlimit --rttime --raw --noheadings -o SOFT,HARD
