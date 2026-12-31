paths() { test "$1" -ef "$2" || printf distinct; }
paths <(echo y) <(echo y)
