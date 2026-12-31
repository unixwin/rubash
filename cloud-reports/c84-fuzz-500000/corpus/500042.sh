n=4
a=(ba aaa 'x y')
x=''
r=x
printf '[%s]' "$(printf '<%s>\n' $(($(printf %s $((n & 3))))) ${a[@]: -1:2})" ${a[@]/#a/} "${!r}" >&2
