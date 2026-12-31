# Request an associative binding for a populated indexed array
declare -a track=(a b)
typeset -A track
echo "$?"
declare -p track
