# Expand both ends of a two-node cycle
declare -n east=west
declare -n west=east
echo "<$east><$west>"
