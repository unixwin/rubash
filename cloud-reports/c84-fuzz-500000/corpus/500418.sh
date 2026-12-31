n=1
x='a b a'
p='[aB]'
cat <(cat <(printf '%s:' pre"$((n + 1))"R "${x##$p}" $((${u:-$(($(printf %s $((${u:-4}))) + 1))} * 2))))
