shopt -s nocaseglob
set -- $(printf '%s:' d/.*.txt d/*/a*$((${u:-$((${u:-3} & 3))} % 2 + 1)).?xt) "$((${u:-5} & 3))"
printf '%s\n' "$#" "$@"
