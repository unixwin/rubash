set -- A 'ab c' a
a=('' 'a*' 'a:a')
cat <(printf '[%s]' pre${v:-${2:-x}}_ $((3 % 3)) "${2:-x}") <(printf '[%s]' "${a[$(($(printf %s $((4 + 1))) + 1))%3]}" "${a[@]/%a/${n:-Z}}" ${#@})
