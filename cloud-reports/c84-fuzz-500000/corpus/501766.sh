x='Az ab'
r=x
g='a?'
a=('' 'a*' 'a:a')
n=5
cat < <(printf '<%s>\n' "$(printf '<%s>\n' a${v:-${!r}}_ d/$g.txt ${a[1]/[ab]/X})" ${a[$((${u:-$((n * 2))} & 3))%3]})
