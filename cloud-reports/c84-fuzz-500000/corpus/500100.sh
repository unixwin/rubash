x='a  B'
a=(A 'b c' a)
shopt -s globstar
g='z*'
n=1
cat <(cat <(printf '%s\n' ${x:-${a[$(($((${u:-1})) % 3))%3]}} d/**/$(printf %s "$g").* "$((${u:-$((n))}))"))
