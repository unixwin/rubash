prlimit --pid "$$" --fsize=2047: || exit
ulimit -Sf
ulimit -Hf
prlimit --fsize --raw --noheadings -o SOFT,HARD
