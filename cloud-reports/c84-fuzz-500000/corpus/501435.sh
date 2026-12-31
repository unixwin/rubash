a=(A 'b c' a)
set -- A 'ab c' a
n=4
printf '[%s]' LL${a[@]%a*}_:$# "${#@}" "${a[@]^a}" $((${#a[0]} - $((n % 3)))) > >(cat)
