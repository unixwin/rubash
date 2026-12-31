shopt -s globstar
n=5
a=('a b' '' aba)
x='abBA'
s=$(printf '<%s>\n' L"${v:-$(printf '%s\n' d/**/?$((n % 2 + 1)).?xt "${#a[1]}")}"R "${x/[ab]/<&>}")
printf '%s\n' "${s//a/_}"
