shopt -s extglob
v=nm
printf '<%s>\n' "${v/%@(n|)/_}"
