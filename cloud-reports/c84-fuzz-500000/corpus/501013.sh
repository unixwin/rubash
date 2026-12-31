x='a:b:c'
r=x
a=('a b' '' aba)
set -- "$(cat <(printf '[%s]' "${!r}" ${#a[*]} "$((0 % 3))"))" "${x%*a}"
printf '%s\n' "$#" "$@"
