x='a b a'
a=(ba aaa 'x y')
for i in "$((((${u:-3} == 2) + (5 < ${#x})) % 3))" ${a[*]: -1:2} "${x/?/${n:-Z}}"; do printf '<%s>\n' "$i"; done
