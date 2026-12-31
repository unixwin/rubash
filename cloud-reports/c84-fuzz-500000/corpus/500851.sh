shopt -s nocaseglob
shopt -s dotglob
x='a*b?'
shopt -s nullglob
printf '%s\n' ${v:-$(cat <(printf '%s\n' d/a* d/*/${u:-?[12]}.*))} "${x/[ab]/$(((0 != 5) % 3))}" d/?$((${u:-1} % 2 + 1))
