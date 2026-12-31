ulimit() { builtin ulimit -S "$@"; }
ulimit -n 171 && command ulimit -n && command ulimit -Hn
