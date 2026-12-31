set -- '' 'a*' 'x y'
x='a*b?'
r=x
s=$(printf '[%s]' La"${@:1:2}"_:$# ${!r})
printf '%s\n' "${s//a/_}"
