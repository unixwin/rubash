shopt -s nullglob
g='*'
set -- a bb aba
n=5
b=("${v:-d/$g.?xt}" d/a' '* ${@:1:2} $((${#@} * $(printf %s $((n & 3))))))
printf '%s\n' "${#b[@]}" "${b[@]}"
