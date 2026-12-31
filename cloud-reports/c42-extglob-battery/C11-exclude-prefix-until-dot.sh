shopt -s extglob
v=fee.fi.fo
printf '<%s>\n' "${v##!(fee.fi).}"
