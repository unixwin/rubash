shopt -s extglob
v=prepreheat
printf '<%s>\n' "${v##?(pre)}"
