x='abBA'
set -- 'a b' '' ba
a=(ba aaa 'x y')
b=("$(printf '<%s>\n' ${x#[aA]?} "${x/#?/$(((${#@}?${#a[*]}:${u:-5}) & 3))}")" ${#x})
printf '%s\n' "${#b[@]}" "${b[@]}"
