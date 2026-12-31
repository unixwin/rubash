x='Az ab'
r=x
shopt -s globstar
g='[ab]?'
cat <(printf '<%s>\n' "$(cat <(printf '[%s]' a"${!r}":$# ${!r} d/**/$g.txt))" "${x%%a*}")
