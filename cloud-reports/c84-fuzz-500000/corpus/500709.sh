a=(ba aaa 'x y')
x='a/a.b'
n=1
set -- 'a b' '' ba
printf '[%s]' "${a[1]:-${x^^}}" "${a[*]: $(((3 == n) % 3)):$((${#@}))}" ${x/[ab]/${n:-Z}} > >(cat)
