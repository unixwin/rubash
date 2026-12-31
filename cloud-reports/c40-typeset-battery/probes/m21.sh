# Use a literal closing bracket in a key via a variable
key='end]mark'
declare -A notes
notes["$key"]=ok
echo "${notes[$key]}:${!notes[@]}"
