a=('' 'a*' 'a:a')
set -- 'a b' '' ba
cat <(printf '<%s>\n' "${v:-${#a[1]}}" "$((${#@} * 2))")
