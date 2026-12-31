set -e
for i in {1..16000}; do
    declare -i item=40+2
    declare +i item
done
[[ $i == 16000 && $item == 42 ]]
item=40+2
[[ $item == 40+2 ]]
