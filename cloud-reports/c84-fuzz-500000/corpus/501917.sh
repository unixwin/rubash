g='z*'
x='a  B'
r=x
set -- 'a b' '' ba
n=1
cat <(printf '%s:' "$(cat <(printf '%s\n' d/$(printf %s "$g") "${!r}" "${!r}"))" "$(($(printf %s $(((${#@} != n) * 2))) * 2))")
