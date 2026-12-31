x='abBA'
n=1
r=x
set -- A 'ab c' a
printf '%s\n' $(cat <(printf '%s\n' "${x: $(((${u:-2}?n:n) + 1)):1}" "${!r}" "${!r}")) "${#@}" > >(cat)
