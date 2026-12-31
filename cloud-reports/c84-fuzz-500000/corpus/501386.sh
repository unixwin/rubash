n=2
set -- 'a b' '' ba
a=('' 'a*' 'a:a')
printf '%s:' "$(cat < <(printf '<%s>\n' "$(printf '[%s]' "$(((n < ${#@}) % 3))" "${a[*]^^}")" "$@"))" "$((${#a[1]} * 2))" > >(cat)
