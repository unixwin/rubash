shopt -s nullglob
x='a*b?'
a=(A 'b c' a)
p='a'
n=4
g='?'
cat <(printf '%s\n' "$(printf '[%s]' ad/${u:-a' '*}.*R ${x: -1:$((${u:-2} + 1))} ${a[*]/%?/<&>})" ${a[@]/%$p/${n:-Z}}) <(printf '%s\n' ${a[$(((n?${u:-3}:5)))%3]} "$((n % 3))" d/$(printf %s "$g").txt)
