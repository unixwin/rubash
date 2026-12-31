# Assign a negative index with no last element
declare -a bay=()
bay[-1]=x
echo "after:$?:${#bay[@]}"
