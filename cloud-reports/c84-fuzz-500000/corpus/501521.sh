x='abBA'
a=(ba aaa 'x y')
shopt -s nullglob
set -- 'a b' '' ba
b=("$(printf '[%s]' "$(printf '%s:' ${x##a*} d/*/{a,b}** "${a[1]}")" d/${u:-a*})" "${@//a/B}")
(( ${#b[@]} > $((${u:-1})) ))
