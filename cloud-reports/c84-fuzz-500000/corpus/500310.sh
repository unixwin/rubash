a=(A 'b c' a)
x=''
r=x
for i in "$(($((${u:-$((${#a[*]} & 3))} * 2)) % 3))" "${!r}"; do printf '<%s>\n' "$i"; done
