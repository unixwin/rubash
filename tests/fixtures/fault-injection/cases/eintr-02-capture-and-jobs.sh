# arm: eintr
# about: EINTR storms around command substitution capture, an async wait and a pipeline reader
# gnu-source: subst.c:7143 command_substitute (read_comsub EINTR retry); jobs.c:3064 wait_for; builtins/wait.def
# plan: eintr=3/24
# needs: ok
v=$(./ok /d /c exit 0; echo captured); echo "comsub=$? v=$v"
./ok /d /c exit 0 & p=$!; wait $p; echo "bg=$?"
printf 'x\ny\n' | while read -r l; do echo "<$l>"; done; echo "ps=${PIPESTATUS[*]}"
