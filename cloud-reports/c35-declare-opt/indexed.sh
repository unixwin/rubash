set -e
for i in {1..12000}; do
    declare -a items=(zero one two three four five six "$i")
done
[[ ${#items[@]} == 8 && ${items[0]} == zero && ${items[7]} == 12000 ]]
