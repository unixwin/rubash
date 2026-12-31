g='a*'
a=('' 'a*' 'a:a')
printf '<%s>\n' ad/$(printf %s "$g")R "${a[$(((${u:-1} ^ 2) & 3))%3]}" > >(cat)
