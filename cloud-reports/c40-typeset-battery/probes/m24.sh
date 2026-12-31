# Pass four separately quoted members to an associative initializer
pairs=(x 'a b' y c)
typeset -A labels=("${pairs[0]}" "${pairs[1]}" "${pairs[2]}" "${pairs[3]}")
echo "${labels[x]-missing}:${labels[y]-missing}"
