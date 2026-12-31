set -e
for i in {1..30000}; do
    typeset item=$i
done
[[ $item == 30000 ]]
