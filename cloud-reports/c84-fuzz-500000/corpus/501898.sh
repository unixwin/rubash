shopt -s dotglob
shopt -s nullglob
x='Az ab'
cat <(printf '<%s>\n' pred/${u:-a' '*}R d/a*$(((2 > ${#x}) % 2 + 1)).txt)
