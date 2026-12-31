g='[!x]*'
shopt -s globstar
n=5
a=('a b' '' aba)
set -- A 'ab c' a
x='abBA'
p='[aB]'
cat <(printf '[%s]' ad/*/$(printf %s "$g").*_ d/**/$g "$((((n + ${#a[*]}) ^ ${#@}) & 3))") <(printf '[%s]' ${x/%$p/X} d/*/$(printf %s "$g").txt "$((((n > ${u:-2})?${#@}:${u:-5}) * 2))")
