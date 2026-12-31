x='a b a'
set -- A 'ab c' a
shopt -s nullglob
g='a*'
a=('a b' '' aba)
r=x
cat <(printf '<%s>\n' "$(cat <(printf '[%s]' "$(printf '[%s]' "${x#*a}" "${#@}")" d/$(printf %s "$g")))" ${a[$(($(printf %s $((4 % 3))) % 3))%3]} d/$(printf %s "$g")*) <(printf '%s:' ${x^^} "${!r}" "${!r}")
