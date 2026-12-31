x='Az ab'
p='*a'
for i in "${v:-${w:=$(((${u:-5} < $(printf %s $((5 % 3)))) * 2))}}" "${x%$p}"; do printf '<%s>\n' "$i"; done
