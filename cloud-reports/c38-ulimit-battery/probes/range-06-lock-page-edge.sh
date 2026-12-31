prlimit --pid "$$" --memlock=4095:4097 || exit
ulimit -Sl
ulimit -Hl
prlimit --memlock --raw --noheadings -o SOFT,HARD
