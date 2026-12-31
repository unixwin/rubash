n=2
set -- a bb aba
a=('a b' '' aba)
cat <(cat <(printf '<%s>\n' "$(cat <(printf '%s:' "${v:-${u-$((($((n % 3)) | 5) & 3))}}" $((n & 3))))" "${#@}" "${a[@]##[aA]?}"))
