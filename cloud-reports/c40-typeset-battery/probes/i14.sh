# Coerce the value returned by read
declare -i qty
read -r qty <<< '11 + 4'
echo "$qty"
