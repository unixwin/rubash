x='Az ab'
p='a'
s=$(printf '%s\n' "${v:-${x^^[ab]}}" "${x//$p/X}")
printf '%s\n' "${s//a/_}"
