x='Az ab'
set -- A 'ab c' a
n=1
for i in "${x#[aA]?}" "${@:1:2}" $((${#x} + $(printf %s $((n & 3))))); do printf '<%s>\n' "$i"; done
