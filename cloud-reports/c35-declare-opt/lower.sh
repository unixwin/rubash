set -e
for i in {1..16000}; do
    declare -l item=MiXeD
    declare +l item
done
[[ $i == 16000 && $item == mixed ]]
item=MiXeD
[[ $item == MiXeD ]]
