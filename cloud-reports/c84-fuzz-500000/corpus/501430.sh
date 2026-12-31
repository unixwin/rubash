x='a*b?'
r=x
set -- '' 'a*' 'x y'
s=$(printf '<%s>\n' "${!r}" ${@:1:2})
printf '%s\n' "${s//a/_}"
