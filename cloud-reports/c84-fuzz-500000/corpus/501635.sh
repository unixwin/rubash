set -- '' 'a*' 'x y'
x='Az ab'
a=('' 'a*' 'a:a')
n=2
printf '%s\n' "${u-$@}" ${x%%a*} $((${#a[@]} - (n > ${#x}))) > >(cat)
