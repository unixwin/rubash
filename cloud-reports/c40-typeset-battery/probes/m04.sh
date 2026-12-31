# Initialize with alternating keys and values and a dangling key
declare -A slate=(sun hot ice cold fog)
echo "${slate[sun]}:${slate[ice]}:${slate[fog]-absent}"
