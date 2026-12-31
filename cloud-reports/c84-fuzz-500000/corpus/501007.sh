a=(A 'b c' a)
x='Az ab'
set -- A 'ab c' a
printf '%s:' pre${w:=${#a[0]}}:$# "${x%*a}" ${#@} $((${#@} * ${u:-4}))
