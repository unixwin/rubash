g='a?'
x=''
for i in "$(printf '%s\n' pred/$g.*:$# ${x: 1:1} "$((${u:-2} % 3))" > >(cat))" "${x}"; do printf '<%s>\n' "$i"; done
