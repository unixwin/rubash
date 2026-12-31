g='z*'
a=('a b' '' aba)
n=5
shopt -s dotglob
printf '%s:' d/$(printf %s "$g") "${a[$(((0?n:${u:-5}) * 2))%3]}" d/${u:-a' '*}.txt
