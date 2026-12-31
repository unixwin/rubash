i=0
sequence=('sequence[++i]+1' 'sequence[++i]*2' 7)
start='sequence[i]'
printf '%s %s\n' "$((start))" "$i"
