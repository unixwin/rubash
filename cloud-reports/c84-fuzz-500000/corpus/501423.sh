a=('a b' '' aba)
p='?b*'
n=1
x='Az ab'
set -- 'a b' '' ba
cat < <(printf '%s\n' "${a[@]/#a/X}" ${a[*]/#$p/<&>} "$((((${u:-4} * n)?${#x}:${#@}) & 3))")
