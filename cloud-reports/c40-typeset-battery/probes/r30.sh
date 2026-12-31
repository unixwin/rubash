# Unset an entire readonly associative binding
declare -Ar cell=([k]=value)
unset cell
echo "$?:${cell[k]-gone}"
