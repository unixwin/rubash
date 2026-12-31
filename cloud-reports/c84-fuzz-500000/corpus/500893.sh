a=('a b' '' aba)
p='[aB]'
set -- a bb aba
n=2
printf '%s\n' L"${a[@]%%$p}"R $(($(printf %s $((3 & 3))) + 1)) ${a[$(((${#@} > n) % 3))%3]}
