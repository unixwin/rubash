shopt -s nullglob
set -- '' 'a*' 'x y'
a=(A 'b c' a)
n=1
cat <(cat <(printf '<%s>\n' prepre${v:-d/${u:-[ab]?}.*}RR d/*.?xt $((${#@} + (${#a[*]} < n)))))
