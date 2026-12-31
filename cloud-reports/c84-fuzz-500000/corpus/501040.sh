a=(ba aaa 'x y')
set -- A 'ab c' a
for i in $(cat <(cat <(printf '%s:' "${a[@]@U}" "${@: -2}"))) "$((5))"; do printf '<%s>\n' "$i"; done
