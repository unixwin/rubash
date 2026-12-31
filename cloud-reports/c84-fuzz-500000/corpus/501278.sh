x=''
set -- A 'ab c' a
a=(A 'b c' a)
n=4
cat <(printf '%s:' "${x: -1:1}" ${2:-x} "${x%%*a}" $((${#@} + (${#a[@]}?${u:-5}:n))))
