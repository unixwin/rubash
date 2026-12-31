x='a  B'
r=x
shopt -s nocaseglob
b=("${!r}" d/a*$(($((0 + 1)) % 2 + 1)).txt)
printf '%s\n' "${#b[@]}" "${b[@]}"
