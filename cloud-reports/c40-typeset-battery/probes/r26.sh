# Assign through a mapfile destination protected by readonly
declare -ar log=(old)
mapfile -t log <<< 'replacement'
echo "$?/${log[*]}"
