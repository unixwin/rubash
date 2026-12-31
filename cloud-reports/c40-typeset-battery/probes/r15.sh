# Replace one element of a readonly indexed array
declare -ar list=(first second)
list[1]=new
echo "$?:${list[*]}"
