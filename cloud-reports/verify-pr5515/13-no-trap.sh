i=0
for ((; i<3; )); do ((++i)); done
[[ $i -eq 3 ]] && echo "$i"
