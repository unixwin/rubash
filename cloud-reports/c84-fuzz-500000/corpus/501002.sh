x='a/a.b'
r=x
a=('a b' '' aba)
n=5
shopt -s nocaseglob
cat <(printf '%s:' "$(cat <(cat <(printf '%s:' "${u:-${!r}}" d/[ab]$((4 % 2 + 1))* ${a[@]: $((n)):$((${u:-1} * 2))})))" "${!r}" d/${u:-[!b]*}*)
