# Recompute the append index after deleting the highest element
declare -a stack=([1]=l [8]=h)
unset 'stack[8]'
stack+=(m)
echo "${!stack[@]}|${stack[*]}"
