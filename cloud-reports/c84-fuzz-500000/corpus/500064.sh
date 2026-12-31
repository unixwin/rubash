shopt -s dotglob
a=('' 'a*' 'a:a')
n=2
x='a b a'
r=x
printf '<%s>\n' "$(printf '%s:' $(printf '[%s]' Ld/[ab]$(((${#a[0]} | n) % 2 + 1)).*:$# ${a[$(((${#x} ^ n) * 2))%3]} d/${u:-z?}.?xt > >(cat)) d/${u:-[!b]*}.* ${!r})" "${a[@]%%*a}"
