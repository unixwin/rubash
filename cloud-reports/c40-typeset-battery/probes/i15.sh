# Assign through a default-value expansion
declare -i total
echo "${total:=10-3}"
echo "$total"
