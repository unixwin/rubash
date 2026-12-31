set -- 'a b' '' ba
a=('' 'a*' 'a:a')
n=2
cat < <(printf '%s\n' "$@" ${a[$((${u:-$((n & 3))} * 2))%3]})
