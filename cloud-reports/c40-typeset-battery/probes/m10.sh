# Distinguish negative-looking keys from relative positions
declare -A days=([-1]=yesterday [0]=today)
days[-1]+=!
echo "${days[-1]},${days[0]}"
