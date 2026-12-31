# Follow a reference to a sparse array in length and key expansions
declare -a sparse=([3]=x [7]=y)
typeset -n view=sparse
echo "${#view[@]}:${!view[@]}:${view[-1]}"
