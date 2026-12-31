a=(ba aaa 'x y')
shopt -s nullglob
g='[ab]?'
b=("$((${#a[1]} * 2))" d/$g.?xt)
printf '%s\n' "${#b[@]}" "${b[@]}"
