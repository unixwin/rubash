shopt -s nocaseglob
shopt -s globstar
a=('a b' '' aba)
n=3
cat < <(printf '%s\n' d/${u:-{a,b}*}.?xt d/**/${u:-z?}.txt $((${#a[1]} + ${u:-$((n + 1))})))
