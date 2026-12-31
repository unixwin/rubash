# Bind to an element whose index changes between accesses
declare -a fruit=(fig nut)
i=0
declare -n item='fruit[i]'
echo "$item"
i=1
item=plum
declare -p fruit item
