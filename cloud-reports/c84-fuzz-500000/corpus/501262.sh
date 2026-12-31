x=''
a=('a b' '' aba)
set -- '' 'a*' 'x y'
n=1
for i in "${x@Q}" "${a[1]: $(((${#@} ^ ${#@}) & 3)):$(((n & ${#a[@]}) & 3))}"; do printf '<%s>\n' "$i"; done
