# Delete a member of a readonly associative array
declare -Ar cell=([k]=value)
unset 'cell[k]'
echo "$?:${cell[k]-gone}"
