a=(A 'b c' a)
set -- A 'ab c' a
x='a/a.b'
r=x
b=($(cat <(printf '%s:' "${a[1]//?/${n:-Z}}" "$((${#a[1]} + 1))")) "$((${#@} & 3))" "${!r}")
printf '%s\n' "${#b[@]}" "${b[@]}"
