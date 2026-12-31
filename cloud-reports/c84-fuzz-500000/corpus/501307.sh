a=(ba aaa 'x y')
n=5
set -- a bb aba
x='a*b?'
s=$(printf '%s:' "${a[1]/a/<&>}" $((${u:-$(((n * ${#@}) & 3))} & 3)) ${x: $(((${u:-4} > 5) % 3)):2})
printf '%s\n' "${s//a/_}"
