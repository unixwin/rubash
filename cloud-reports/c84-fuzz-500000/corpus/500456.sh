g='[!x]*'
a=('a b' '' aba)
set -- '' 'a*' 'x y'
cat <(printf '<%s>\n' "$(cat <(printf '[%s]' d/$(printf %s "$g")* ${#a[0]}))" "${#@}") <(printf '<%s>\n' "$(($(($(printf %s $((${u:-1}))) + 1)) & 3))" $((${u:-2})) "${a[$(($(printf %s $((${u:-3} & 3))) + 1))%3]}")
