# Declare using subscript syntax without initializing an element
declare -a 'lane[12]'
declare -p lane
echo "${#lane[@]}"
