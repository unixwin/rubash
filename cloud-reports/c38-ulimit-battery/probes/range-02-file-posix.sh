prlimit --pid "$$" --fsize=513:4095 || exit
set -o posix
ulimit -Sf
ulimit -Hf
prlimit --fsize --raw --noheadings -o SOFT,HARD
