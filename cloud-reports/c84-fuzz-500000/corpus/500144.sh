set -- A 'ab c' a
a=('a b' '' aba)
b=(L"$*"R ${a[@]/%a/X} $((${#a[0]} * ${#a[0]})))
printf '%s\n' "${#b[@]}" "${b[@]}"
