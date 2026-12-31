shopt -s globstar
g='[ab]?'
set -- 'a b' '' ba
a=('a b' '' aba)
n=1
cat <(printf '[%s]' "$(cat < <(printf '<%s>\n' d/**/$g.* ${@: -2}))" "${a[@]/[ab]/$((${u:-$((n + 1))} + 1))}")
