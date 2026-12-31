# Try to remove the indexed attribute from an empty array
typeset -a belt=()
declare +a belt
echo "$?"
declare -p belt
