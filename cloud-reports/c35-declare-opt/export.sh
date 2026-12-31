set -e
item=constant
for i in {1..30000}; do
    export item
    export -n item
done
[[ $i == 30000 && $item == constant ]]
declare -p item
