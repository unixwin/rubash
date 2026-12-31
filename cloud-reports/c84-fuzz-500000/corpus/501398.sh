x='a:b:c'
a=(ba aaa 'x y')
r=x
printf '<%s>\n' "${w:=${x:-$(printf '%s:' ${a[@]/#?/$(($((${u:-2} * 2)) * 2))} "${!r}")}}" ${x%[aA]?} "${!r}"
