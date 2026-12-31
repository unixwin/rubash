a=('a b' '' aba)
p='a*'
set -- '' 'a*' 'x y'
printf '%s\n' "${a[1]/$p/$((1 * 2))}" "${#@}" > >(cat)
