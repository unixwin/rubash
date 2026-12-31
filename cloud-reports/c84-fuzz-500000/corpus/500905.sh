set -- a bb aba
a=('a b' '' aba)
for i in "$(cat <(printf '<%s>\n' "${v:-${#@}}" "$(((${#@} * $(printf %s $((3 & 3)))) & 3))" "$((0 + 1))"))" "${a[*]%%*a}" "${a[$(($((2 * 2)) % 3))%3]}"; do printf '<%s>\n' "$i"; done
