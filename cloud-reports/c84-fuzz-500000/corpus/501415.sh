set -- '' 'a*' 'x y'
x='Az ab'
shopt -s nocaseglob
g='[!x]*'
n=2
b=("$(cat <(cat <(printf '<%s>\n' "$*" ${x} d/$(printf %s "$g"))))" "$((n + 1))" d/?[12].*)
printf '%s\n' "${#b[@]}" "${b[@]}"
