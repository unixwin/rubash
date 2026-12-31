a=(A 'b c' a)
shopt -s nullglob
printf '<%s>\n' ${u-$((${u:-$(($((${#a[1]} * 2))))}))} ${a[@]/%a/} d/[ab]$((${#a[0]} % 2 + 1))*
