a=(A 'b c' a)
set -- 'a b' '' ba
x='a  B'
b=("$(printf '<%s>\n' ${a[@]#*a} "${@//a/B}")" ${x%%[aA]?} d/*/**)
printf '%s\n' "${#b[@]}" "${b[@]}"
