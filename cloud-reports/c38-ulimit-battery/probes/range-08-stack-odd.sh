prlimit --pid "$$" --stack=8388607:8388609 || exit
ulimit -Ss
ulimit -Hs
prlimit --stack --raw --noheadings -o SOFT,HARD
