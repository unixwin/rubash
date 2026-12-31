shopt -s extglob
v=31la4ba55
printf '<%s>\n' "${v//+([[:digit:]])}"
