a=(ba aaa 'x y')
x='a*b?'
r=x
n=3
cat <(cat <(printf '%s:' ${a[@]^^[ab]} "${x/%?/${n:-Z}}" "${!r}" $((${#a[0]} - (n?4:1)))))
