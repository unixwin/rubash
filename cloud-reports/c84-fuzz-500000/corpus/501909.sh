x='Az ab'
cat <(printf '<%s>\n' "${x}" "${x/%a/$((${u:-$((5 & 3))} * 2))}")
