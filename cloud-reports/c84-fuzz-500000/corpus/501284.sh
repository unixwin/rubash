set -- A 'ab c' a
a=(A 'b c' a)
g='*'
x='aba'
cat <(cat <(printf '<%s>\n' $(cat <(printf '%s:' pre"$(cat <(printf '<%s>\n' "${@:1:2}" "${a[@]: 1:2}" ${a[@]/a/X}))"_ d/$(printf %s "$g")*) <(printf '%s\n' ${@:1:2} "${x%[aA]?}")) "${x//[ab]/<&>}"))
