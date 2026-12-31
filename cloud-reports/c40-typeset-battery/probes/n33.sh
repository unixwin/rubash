# Read and write through exactly eight links
value=bottom
declare -n h=value g=h f=g e=f d=e c=d b=c a=b
echo "${a-missing}"
a=changed
echo "$?:$value"
