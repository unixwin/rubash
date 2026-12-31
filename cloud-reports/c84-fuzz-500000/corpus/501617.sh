shopt -s nullglob
a=('' 'a*' 'a:a')
x='abBA'
n=3
printf '%s:' "${u-d/z?.*}" ${a[@]%*a} "${#x}" $((${#a[1]} - $(printf %s $((n % 3)))))
