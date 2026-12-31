shopt -u compat43
stop() { break; }
for n in 1 2; do stop; echo "$n"; done
