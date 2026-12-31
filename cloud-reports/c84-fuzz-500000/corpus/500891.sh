n=5
x=''
a=(ba aaa 'x y')
set -- A 'ab c' a
cat <(printf '%s:' "$((((n - ${u:-5})?${#x}:n)))" ${a[$(((n?${#a[@]}:${u:-2}) * 2))%3]} "$*")
