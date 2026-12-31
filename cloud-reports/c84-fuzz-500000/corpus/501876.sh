set -- 'a b' '' ba
n=4
x='a:b:c'
cat <(cat <(printf '%s\n' "$(($(printf %s $(((1?${#@}:n))))))" $* "${x//?/}"))
