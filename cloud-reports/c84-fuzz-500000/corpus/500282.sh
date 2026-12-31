x='a/a.b'
n=4
shopt -s globstar
set -- 'a b' '' ba
printf '%s:' "${x: $((n & 3)):1}" d/**/[!b]* "$(($(printf %s $(((n?${#@}:1) + 1))) & 3))" > >(cat)
