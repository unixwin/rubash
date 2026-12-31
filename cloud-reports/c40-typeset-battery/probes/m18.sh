# Store an empty associative value and test presence
declare -A gaps=([hill]='')
echo "${gaps[hill]+set}:${gaps[hill]:-empty}:${gaps[valley]-absent}"
