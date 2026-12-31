a=('a b' '' aba)
x='a:b:c'
n=2
s=$(printf '[%s]' d/*/${u:-[!b]*}.?xt "${#a[@]}" "${x: -1:$(($(printf %s $((n % 3))) * 2))}")
printf '%s\n' "${s//a/_}"
