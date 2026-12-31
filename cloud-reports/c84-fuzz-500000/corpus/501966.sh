a=('a b' '' aba)
cat <(printf '[%s]' "$((4 + 1))" "${a[@]: 1:2}")
