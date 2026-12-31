shopt -s nocaseglob
x='a:b:c'
r=x
set -- d/a*$((${#x} % 2 + 1))* ${!r}
printf '%s\n' "$#" "$@"
