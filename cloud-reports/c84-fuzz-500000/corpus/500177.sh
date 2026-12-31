n=4
x='Az ab'
cat < <(printf '[%s]' "$((((n > n) == 1) * 2))" ${x^^[ab]})
