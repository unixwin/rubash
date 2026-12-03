# arm: eintr
# about: EINTR storms on the read and wait boundaries are retried transparently (GNU oracle = the fault-free run)
# gnu-source: lib/sh/zread.c zread (EINTR retry); builtins/read.def read_builtin; jobs.c:3064 wait_for
# plan: eintr=5/40
# needs: ok input.txt
lines=''; while IFS= read -r line; do lines="$lines[$line]"; done < input.txt; echo "loop=$lines"
mapfile -t arr < input.txt; echo "mapfile=${#arr[@]}:${arr[*]}"
read -r -n 3 a < input.txt; read -r -N 4 b < input.txt; echo "n=[$a][$b]"
read -r x y <<EOF
one two
EOF
echo "heredoc=[$x][$y]"
n=0; while read -r w; do n=$((n+1)); done <<< "a
b
c"; echo "herestring=$n"
./ok /d /c exit 0; echo "wait=$?"
