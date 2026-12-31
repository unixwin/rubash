x=''
n=1
a=('' 'a*' 'a:a')
p='?'
s=$(printf '<%s>\n' $(printf '[%s]' "${v:-${x#*a}}" "$((n % 3))" "${a[$((n + 1))%3]}") ${x%$p})
printf '%s\n' "${s//a/_}"
