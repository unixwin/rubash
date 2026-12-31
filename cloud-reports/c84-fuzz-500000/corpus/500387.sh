x='a/a.b'
a=(A 'b c' a)
printf '[%s]' "${x:-${v:-$(cat <(printf '%s:' d/${u:-[ab]?}* ${x%%[aA]?}))}}" "${a[@]%%a*}"
