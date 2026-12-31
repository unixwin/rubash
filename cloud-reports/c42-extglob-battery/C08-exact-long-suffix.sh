shopt -s extglob
v=eastbound
printf '<%s>\n' "${v%%@(bound|eastbound)}"
