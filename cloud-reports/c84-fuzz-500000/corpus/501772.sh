set -- a bb aba
a=(ba aaa 'x y')
s=$(printf '%s\n' "$(cat < <(printf '[%s]' "$*" "$((${u:-3}))"))" "$@" ${#a[0]})
printf '%s\n' "${s//a/_}"
