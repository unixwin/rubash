# Try to add the nameref flag to an existing indexed array
declare -a cards=(a b)
typeset -n cards
echo "$?"
declare -p cards
