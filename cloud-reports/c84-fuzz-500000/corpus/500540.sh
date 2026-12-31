a=(A 'b c' a)
x='a b a'
b=(pre${v:-$(cat <(printf '%s\n' ${a[$(($(printf %s $((0 & 3))) % 3))%3]} "${x#*a}" ${x@U}))}_ d/${u:-[ab]?}.txt)
printf '%s\n' "${#b[@]}" "${b[@]}"
