set -- '' 'a*' 'x y'
x='a/a.b'
r=x
a=(ba aaa 'x y')
p='a'
printf '%s\n' "$(printf '<%s>\n' "${#@}" ${!r} "${!r}")" ${a[@]#$p} "$((($(printf %s $((5 % 3))) > $(printf %s $((${#x}))))))"
