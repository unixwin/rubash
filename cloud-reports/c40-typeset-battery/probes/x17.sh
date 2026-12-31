# Remove export from a readonly variable
declare -rx unit=watt
declare +x unit
echo "$?"
declare -p unit
/usr/bin/printenv unit
