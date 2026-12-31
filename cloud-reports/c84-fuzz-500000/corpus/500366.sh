g='a?'
x='a/a.b'
p='?'
for i in d/$(printf %s "$g").?xt "${x/?/${n:-Z}}" ${x//$p/X}; do printf '<%s>\n' "$i"; done
