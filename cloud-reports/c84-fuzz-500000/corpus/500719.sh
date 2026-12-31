shopt -s nullglob
g='z*'
set -- a bb aba
shopt -s globstar
a=('' 'a*' 'a:a')
cat < <(printf '%s\n' $(cat <(cat <(printf '[%s]' d/$g.txt "${@//a/B}" d/**/[ab]$(((${u:-2} != ${#a[@]}) % 2 + 1)).*))) "${@: -2}")
