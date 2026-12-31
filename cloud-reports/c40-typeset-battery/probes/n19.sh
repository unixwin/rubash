# Write into a three-node cycle and list its links
declare -n x1=x2 x2=x3 x3=x1
x1=stamp
echo "$?"
declare -p x1 x2 x3
