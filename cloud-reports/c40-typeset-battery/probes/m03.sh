# Expand a key with whitespace and glob characters
declare -A drawer
key='a * ?'
drawer["$key"]='red blue'
echo "${drawer[$key]}|${!drawer[@]}"
