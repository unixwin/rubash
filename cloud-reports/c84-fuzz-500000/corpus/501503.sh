shopt -s dotglob
g='[!x]*'
a=('' 'a*' 'a:a')
printf '[%s]' d/$(printf %s "$g").?xt d/*/$g.* "${a[$(($((${u:-1} * 2)) % 3))%3]}" > >(cat)
