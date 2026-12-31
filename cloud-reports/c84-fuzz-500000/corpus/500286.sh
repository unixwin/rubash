a=(ba aaa 'x y')
x='Az ab'
set -- $(printf '[%s]' "${v:-$((${u:-$((4))} * 2))}" ${a[$((4 + 1))%3]}) $(($(printf %s $((${u:-1}))))) ${x/#[ab]/<&>}
printf '%s\n' "$#" "$@"
