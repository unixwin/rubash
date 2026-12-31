n=1
x='abBA'
shopt -s nullglob
b=(${v:-$((((4 * n) + (2 | n)) * 2))} "${#x}" d/*/?$(((${u:-5} & n) % 2 + 1))*)
printf '%s\n' "${#b[@]}" "${b[@]}"
