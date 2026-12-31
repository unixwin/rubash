prlimit --pid "$$" --locks=18446744073709551614:unlimited || exit
ulimit -Sx
ulimit -Hx
prlimit --locks --raw --noheadings -o SOFT,HARD
