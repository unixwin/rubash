# Attempt to clear readonly with a plus option
declare -r top=high
typeset +r top
echo "$?"
declare -p top
