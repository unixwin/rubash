shopt -s nocaseglob
printf '%s:' d/?[12].txt d/?$((${u:-5} % 2 + 1))
