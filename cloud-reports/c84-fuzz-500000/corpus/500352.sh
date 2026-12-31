x='a*b?'
a=('' 'a*' 'a:a')
printf '<%s>\n' $(cat <(cat <(printf '<%s>\n' ${x:-${x##a*}} $((${#x} & 3))))) ${a[1],,} "${x: -1:2}" >&2
