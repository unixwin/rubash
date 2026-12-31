a=('a b' '' aba)
shopt -s globstar
n=4
set -- 'a b' '' ba
g='[!x]*'
cat <(cat <(printf '[%s]' "$(printf '<%s>\n' "$(((5 != (4?${#a[@]}:${u:-4})) * 2))" d/**/?$(((n & ${u:-3}) % 2 + 1)) "${@:1:2}")" d/*/$(printf %s "$g")* "${#a[1]}"))
