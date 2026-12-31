n=2
shopt -s nullglob
g='a*'
a=('' 'a*' 'a:a')
cat <(printf '<%s>\n' a$(cat <(printf '[%s]' $((((n > n) & (n < n)) & 3)) d/*/$(printf %s "$g").txt "$((($((3 & 3)) * n) % 3))")):$# "${a[$(((n == ${#a[@]})))%3]}")
