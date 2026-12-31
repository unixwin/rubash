x=''
n=3
a=(ba aaa 'x y')
shopt -s globstar
set -- A 'ab c' a
cat <(printf '%s\n' "${#x}" $(((n - (n < 5)) % 3)) "${#a[0]}") <(printf '<%s>\n' d/**/?[12]* "$((((${u:-2} == ${#x})?${#@}:${u:-2}) + 1))")
