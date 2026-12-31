# Split a single array expansion into alternating associative fields
pairs=(x 'a b' y c)
typeset -A labels=("${pairs[@]}")
echo "${labels[x]-missing}:${labels[y]-missing}"
