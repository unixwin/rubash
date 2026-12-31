x='abBA'
a=(ba aaa 'x y')
n=2
set -- '' 'a*' 'x y'
cat <(printf '%s:' $(cat <(cat <(printf '%s\n' $(cat <(printf '[%s]' "${x/?/X}" ${a[$(((${u:-4} * n)))%3]})) ${a[1]/?/X}))) ${@:1:2} "${a[*]@Q}")
