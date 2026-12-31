# Add lowercase mode to an existing array and rewrite one member
declare -a file=(AA BB)
declare -l file
file[1]=CC
echo "${file[*]}"
