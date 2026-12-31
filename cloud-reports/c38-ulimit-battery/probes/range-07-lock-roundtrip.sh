prlimit --pid "$$" --memlock=3073:8187 || exit
ulimit -Sl "$(ulimit -Sl)"
prlimit --memlock --raw --noheadings -o SOFT,HARD
