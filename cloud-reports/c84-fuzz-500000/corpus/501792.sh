set -- A 'ab c' a
a=('a b' '' aba)
cat < <(printf '%s\n' "$(printf '%s\n' "$*" "${a[@]}" "${a[1]: -1:2}" > >(cat))" "${#a[1]}")
