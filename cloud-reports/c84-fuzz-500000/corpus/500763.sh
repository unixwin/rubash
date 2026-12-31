a=(ba aaa 'x y')
set -- a bb aba
x='aba'
r=x
n=3
shopt -s nocaseglob
cat <(printf '[%s]' L"${a[*]: 1:$((${#a[@]} * 2))}"_ ${@//a/B}) <(printf '<%s>\n' "${!r}" "${x: $(((4 != n) + 1)):2}" d/*/?$((${u:-3} % 2 + 1)).?xt)
