n=5
a='--n ? b+2 : 0'
b='--n ? a+3 : 1'
printf '%s %s\n' "$((a))" "$n"
