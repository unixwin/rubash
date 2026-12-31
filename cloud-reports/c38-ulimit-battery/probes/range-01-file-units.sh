prlimit --pid "$$" --fsize=1023:2049 || exit
ulimit -Sf
ulimit -Hf
prlimit --fsize --raw --noheadings -o SOFT,HARD
