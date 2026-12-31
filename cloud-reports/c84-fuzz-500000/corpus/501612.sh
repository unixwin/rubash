for i in "${v:-ad/*/?[12].*R}" "$((${u:-3} & 3))"; do printf '<%s>\n' "$i"; done
