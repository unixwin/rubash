# Delete an existing readonly indexed element
declare -ar cell=([3]=value)
unset 'cell[3]'
echo "$?:${cell[3]-gone}"
