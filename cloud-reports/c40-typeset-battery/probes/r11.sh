# Reach readonly through an integer expression with a side effect
declare -r lock=4
declare -i out='lock=8'
echo "$?:$lock:$out"
