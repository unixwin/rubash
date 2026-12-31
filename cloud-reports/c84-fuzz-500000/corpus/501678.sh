g='[!x]*'
a=(A 'b c' a)
for i in "${v:-pred/$g_}" "${a[@]/?/}" $((${#a[1]} - $((${u:-1})))); do printf '<%s>\n' "$i"; done
