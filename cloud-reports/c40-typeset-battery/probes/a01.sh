# Promote a scalar to an indexed array and set a distant element
leaf=oak
typeset -a leaf
leaf[8]=elm
echo "${leaf[0]}:${leaf[8]}:${#leaf[@]}"
