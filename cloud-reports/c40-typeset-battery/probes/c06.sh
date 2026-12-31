# Switch from lowercase to uppercase without a new initial value
declare -l pet=BEar
declare -u pet
echo "$pet"
pet=otTer
declare -p pet
