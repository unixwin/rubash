v=$(ulimit -q 323 && prlimit --msgqueue --raw --noheadings -o SOFT,HARD)
echo "$v"
prlimit --msgqueue --raw --noheadings -o SOFT,HARD
