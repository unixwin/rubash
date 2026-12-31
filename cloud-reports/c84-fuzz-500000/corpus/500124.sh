a=(A 'b c' a)
shopt -s nullglob
g='[!x]*'
printf '%s:' a"$((${#a[*]} * 2))":$# d/$g*
