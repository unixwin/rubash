shopt -s extglob
v=aaaaab
printf '<%s>\n' "${v#+(a|aa)}"
