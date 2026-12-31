shopt -s dotglob
x='abBA'
a=('a b' '' aba)
cat <(cat <(printf '<%s>\n' d/*/${u:-*}.?xt ${x/?/${n:-Z}} $((${#a[1]} * ${u:-$((${#a[0]} + 1))}))))
