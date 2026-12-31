shopt -s extglob
v=0x4f-0x3
printf '<%s>\n' "${v/#0x+([[:xdigit:]])/H}"
