n=1
a=('' 'a*' 'a:a')
cat <(printf '[%s]' "$((n % 3))" ${a[$(($(printf %s $((n))) * 2))%3]})
