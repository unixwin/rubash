# Try to remove the associative attribute
declare -A colors=([sky]=blue)
typeset +A colors
echo "$?"
declare -p colors
