set -- A 'ab c' a
x=''
s=$(printf '%s\n' "$*" "${x,,}")
printf '%s\n' "${s//a/_}"
