x='a/a.b'
set -- 'a b' '' ba
n=4
a=(ba aaa 'x y')
cat <(printf '%s:' "${x:-${x#[aA]?}}" "${#x}" $((${#@} * n))) <(printf '%s:' "${a[@]//[ab]/<&>}" "${#@}" "${a[1]^a}")
