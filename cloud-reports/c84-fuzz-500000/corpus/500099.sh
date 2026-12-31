x='a b a'
shopt -s nocaseglob
b=(${x:-${x%*a}} d/** $((${#x} + ${u:-1})))
printf '%s\n' "${#b[@]}" "${b[@]}"
