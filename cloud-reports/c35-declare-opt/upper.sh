set -e
for i in {1..16000}; do
    declare -u item=MiXeD
    declare +u item
done
[[ $i == 16000 && $item == MIXED ]]
item=MiXeD
[[ $item == MiXeD ]]
