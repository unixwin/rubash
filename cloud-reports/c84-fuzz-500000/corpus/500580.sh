a=('a b' '' aba)
g='a?'
cat < <(printf '%s:' "$(cat <(printf '[%s]' "${a[@]/?/${n:-Z}}" d/$g))" "${a[*]^^[ab]}")
