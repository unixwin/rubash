x=''
r=x
g='a?'
a=(ba aaa 'x y')
b=(L"$(cat <(printf '%s\n' d/*/${u:-a*} ${!r}))":$# d/$(printf %s "$g").?xt d/[ab]$((${#a[*]} % 2 + 1)).txt)
(( ${#b[@]} > $(((${#a[1]} != $(printf %s $((3 % 3)))) * 2)) ))
