set -o posix
ulimit -Sf 57 -c 12 && prlimit --core --fsize --raw --noheadings -o RESOURCE,SOFT,HARD
