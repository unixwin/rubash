g='?'
a=('' 'a*' 'a:a')
n=4
printf '%s:' pre$(cat <(printf '%s:' d/*/$g* "${a[@]: $(($(printf %s $((n % 3))) % 3)):1}")):$# "$((${#a[*]} & 3))" >&2
