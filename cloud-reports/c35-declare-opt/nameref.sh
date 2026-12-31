set -e
target=initial
for i in {1..16000}; do
    declare -n ref=target
    ref=$i
    declare +n ref
done
ref=detached
[[ $target == 16000 && $ref == detached ]]
