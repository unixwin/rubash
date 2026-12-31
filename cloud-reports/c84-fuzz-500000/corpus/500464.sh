x='a:b:c'
a=(A 'b c' a)
cat <(printf '%s\n' "${x//a/}" ${a[@]%%*a} d/${u:-*}* $((${#x} - ${u:-3})))
