a=(A 'b c' a)
set -- '' 'a*' 'x y'
n=1
x=''
cat < <(printf '%s:' pre"$(printf '%s:' ${v:-${a[@]/?/$(((${#@}?${#a[0]}:n) % 3))}} ${@//a/B})"R "${x%%a*}")
