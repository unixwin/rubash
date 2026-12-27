declare -i v=5
v+='(v=7, 3)'
printf '%s:%s\n' "$?" "$v"
declare +i v
v+='1+1'
printf '%s:%s\n' "$?" "$v"
