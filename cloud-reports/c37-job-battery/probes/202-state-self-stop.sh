set -m
tick stop &
sleep .08
tick state "$!"
jobs -pr | wc -l
jobs -ps | wc -l
