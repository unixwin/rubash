a=('a b' '' aba)
shopt -s nullglob
g='a*'
printf '[%s]' "${#a[*]}" "$((${u:-$((${u:-2} * 2))}))" d/$(printf %s "$g")* > >(cat)
