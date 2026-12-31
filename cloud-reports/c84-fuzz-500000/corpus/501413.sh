x='a:b:c'
p='*a'
r=x
s=$(printf '%s\n' "$(printf '[%s]' "${x/$p/}" "${!r}")" d/[ab]$((${u:-$((${u:-1} % 3))} % 2 + 1)))
printf '%s\n' "${s//a/_}"
