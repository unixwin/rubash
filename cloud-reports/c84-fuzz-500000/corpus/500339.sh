n=4
a=('' 'a*' 'a:a')
set -- A 'ab c' a
x='abBA'
printf '[%s]' "$(cat <(printf '%s\n' "${v:-$(cat <(printf '[%s]' "$((n * 2))" "${a[@]^^[ab]}"))}" "${@: -2}") <(printf '%s:' "$((((${u:-5} != n) ^ $(printf %s $((${u:-4} & 3))))))" "${#x}"))" "${x@Q}"
