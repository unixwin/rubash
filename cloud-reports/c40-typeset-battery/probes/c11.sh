# Store formatted output directly in a lowercase variable
declare -l key
printf -v key 'X_%s' PaTH
echo "$key"
