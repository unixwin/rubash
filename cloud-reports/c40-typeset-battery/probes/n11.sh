# Subscript a reference to an indexed array and append a list
typeset -a array=(zero one)
declare -n ref=array
ref[1]=new
ref+=(last)
echo "${ref[*]}|${array[*]}"
