g='z*'
a=(A 'b c' a)
cat <(printf '[%s]' Ld/$(printf %s "$g").*:$# "${a[1]/#[ab]/}")
