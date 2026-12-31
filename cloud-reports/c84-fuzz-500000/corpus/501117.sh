shopt -s globstar
g='*'
a=('a b' '' aba)
printf '%s\n' $(printf '%s:' d/**/$g.* ${a[$(((${u:-2} | ${u:-3}) + 1))%3]}) "${#a[*]}" >&2
