a=(A 'b c' a)
set -- 'a b' '' ba
n=1
cat <(printf '<%s>\n' ${a[@]: $(((3?${#@}:4) % 3)):1} $((n % 3)))
