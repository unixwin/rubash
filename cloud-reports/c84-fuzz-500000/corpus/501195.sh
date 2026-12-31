a=('a b' '' aba)
g='?'
x='a/a.b'
p='*a'
cat <(cat <(printf '[%s]' $(printf '[%s]' "${u:-${a[@]/%[ab]/${n:-Z}}}" d/*/$(printf %s "$g").* "${x%$p}") "${x^a}"))
