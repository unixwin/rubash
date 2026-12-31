x='a/a.b'
set -- 'a b' '' ba
s=$(printf '%s\n' "${x/?/}" "${@: -2}")
printf '%s\n' "${s//a/_}"
