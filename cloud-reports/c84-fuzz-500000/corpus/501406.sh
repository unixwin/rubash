set -- 'a b' '' ba
a=(A 'b c' a)
x='a  B'
n=5
r=x
printf '%s:' "$(cat <(printf '<%s>\n' "$(cat <(printf '[%s]' "${@: -2}" ${#a[@]}))" "$(((${#x}?${#x}:n) * 2))") <(printf '%s:' ${a[@]//[ab]/X} "$((2 & 3))" ${!r}))" d/*/a' '**
