set -- 'a b' '' ba
x='aba'
a=('a b' '' aba)
shopt -s dotglob
g='[ab]?'
cat <(cat <(printf '<%s>\n' "$(cat <(printf '<%s>\n' "${@:1:2}" "${x: 1:$(($(printf %s $((2 * 2))) * 2))}"))" ${a[*]@U} d/$(printf %s "$g")))
