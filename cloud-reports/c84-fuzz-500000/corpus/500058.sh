x='a b a'
r=x
n=5
a=('a b' '' aba)
cat <(printf '<%s>\n' "${!r}" ${x/%?/$((${u:-$((n))} & 3))} ${a[@]/#[ab]/X}) <(printf '%s\n' "${x#*a}" $((${u:-$((n * 2))} & 3)))
