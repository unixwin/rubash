aliasfd() { test "$1" -ef "/proc/self/fd/${1##*/}" && echo same; }
aliasfd >(cat)
