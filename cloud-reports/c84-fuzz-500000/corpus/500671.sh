x='a:b:c'
a=(A 'b c' a)
p='a?'
n=4
set -- A 'ab c' a
for i in $(printf '%s\n' d/?$(($((${u:-3} % 3)) % 2 + 1))* ${x^^[ab]}) "${a[@]/$p/}" "$((((n + ${u:-1})?${#@}:${#x}) + 1))"; do printf '<%s>\n' "$i"; done
