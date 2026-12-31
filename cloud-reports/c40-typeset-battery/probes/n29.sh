# Traverse a long chain beyond eight reference bindings
value=bottom
declare -n h=value g=h f=g e=f d=e c=d b=c a=b top=a
echo "${top-missing}"
top=changed
echo "$?:$value"
