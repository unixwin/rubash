x='a  B'
p='?b*'
cat <(printf '<%s>\n' "${x/$p/X}" "$((${#x}))")
