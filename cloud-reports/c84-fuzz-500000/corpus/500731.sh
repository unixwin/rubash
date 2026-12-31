x='Az ab'
set -- 'a b' '' ba
a=('' 'a*' 'a:a')
r=x
cat < <(printf '<%s>\n' a${x:+$(printf '[%s]' "${@//a/B}" ${a[1]/%?/})}R "${!r}")
