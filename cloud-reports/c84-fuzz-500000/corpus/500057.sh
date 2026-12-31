x='a:b:c'
a=(ba aaa 'x y')
printf '[%s]' $(cat <(cat <(printf '<%s>\n' "${x:-$(printf '[%s]' "${a[@]: $(((4 < 4) + 1)):2}" "$((2 & 3))")}" d/${u:-a' '*}))) "$((1 % 3))"
