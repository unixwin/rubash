g='a*'
n=3
set -- 'a b' '' ba
x='a/a.b'
a=('a b' '' aba)
printf '[%s]' $(printf '%s\n' d/*/$(printf %s "$g").txt "$((((n?${u:-2}:2) != ${#@}) * 2))") "${x/#[ab]/<&>}" "${a[@]^^}"
