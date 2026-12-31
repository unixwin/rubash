shopt -s nullglob
g='?'
set -- a bb aba
a=(ba aaa 'x y')
n=1
b=("${v:-d/$g}" "${#@}" "${a[@]}" $((${#@} + n)))
printf '%s\n' "${#b[@]}" "${b[@]}"
