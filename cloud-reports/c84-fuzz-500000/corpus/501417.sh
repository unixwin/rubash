set -- '' 'a*' 'x y'
a=('' 'a*' 'a:a')
shopt -s nullglob
g='[!x]*'
x='aba'
cat <(printf '%s\n' pre"$(cat <(printf '<%s>\n' d/?$(((${u:-4}?${#@}:${#a[@]}) % 2 + 1)).txt ${a[@]: $((${u:-1})):1}))":$# "${@: -2}" d/$g.*) <(printf '[%s]' "${x: $((${#a[0]})):1}" ${a[1]/?/X} "$(($(printf %s $(((2 ^ ${u:-1}) % 3))) & 3))")
