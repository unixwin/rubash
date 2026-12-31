shopt -s extglob
for v in zk 'z()k' 'z*k' zkzk
do
    [[ $v == z*()k ]]
    printf '%s' "$?"
done
printf '\n'
