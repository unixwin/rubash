x='abBA'
shopt -s dotglob
set -- A 'ab c' a
a=(ba aaa 'x y')
printf '<%s>\n' ${w:=${x/?/${n:-Z}}} d/*/[ab]$((${u:-2} % 2 + 1))* d/?$(((${#@} + ${#a[*]}) % 2 + 1)).*
