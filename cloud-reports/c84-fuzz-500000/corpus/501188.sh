n=3
shopt -s nocaseglob
x='a b a'
r=x
a=('a b' '' aba)
cat <(printf '%s\n' $((n + 1)) d/[ab]$(($((${u:-3})) % 2 + 1))) <(printf '[%s]' ${!r} ${#a[@]})
