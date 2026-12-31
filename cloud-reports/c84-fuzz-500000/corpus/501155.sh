shopt -s nullglob
g='[ab]?'
x='abBA'
r=x
a=('' 'a*' 'a:a')
cat <(printf '[%s]' "$(printf '%s:' "$(printf '<%s>\n' d/$(printf %s "$g")* "${x: $((1 % 3)):$(($(printf %s $((${u:-4} % 3))) % 3))}")" "${!r}" > >(cat))" "${#a[*]}")
