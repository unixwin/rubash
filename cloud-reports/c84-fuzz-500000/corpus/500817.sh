x='a b a'
r=x
a=(ba aaa 'x y')
p='*a'
set -- '' 'a*' 'x y'
shopt -s nocaseglob
g='[ab]?'
cat <(printf '<%s>\n' "${v:-$(cat <(printf '[%s]' "${!r}" "${a[@]}" "${x%$p}"))}" "$((${#@} * 2))") <(printf '<%s>\n' "${@//a/B}" d/$(printf %s "$g")* "${x//?/}")
