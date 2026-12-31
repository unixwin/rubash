shopt -s extglob
v=bay-1-42-7
printf '<%s>\n' "${v%%+(-+([0-9]))}"
