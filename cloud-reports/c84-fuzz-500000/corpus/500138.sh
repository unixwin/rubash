a=('a b' '' aba)
shopt -s globstar
g='[!x]*'
shopt -s nullglob
x='a:b:c'
r=x
b=($(cat <(printf '%s:' "${u:-$(cat <(printf '[%s]' "${#a[0]}" d/**/$(printf %s "$g")* d/?[12].*))}" ${!r})) $((${u:-$(((${u:-1} ^ 0) + 1))} * 2)))
printf '%s\n' "${#b[@]}" "${b[@]}"
