x='a  B'
shopt -s nullglob
shopt -s globstar
b=("${x:-${v:-${v:-d/a' '**}}}" d/**/?$(((${u:-1} - ${u:-5}) % 2 + 1)) d/**/[ab]$(((0 | 1) % 2 + 1)).*)
printf '%s\n' "${#b[@]}" "${b[@]}"
