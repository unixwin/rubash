n=5
a=(ba aaa 'x y')
g='[!x]*'
s=$(printf '[%s]' pre$(printf '[%s]' L"$((n))"R "$(((n < ${#a[0]}) + 1))" "$((${u:-$(((2 - 1) + 1))} % 3))"):$# d/$(printf %s "$g"))
printf '%s\n' "${s//a/_}"
