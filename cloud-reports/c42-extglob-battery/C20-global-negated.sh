shopt -s extglob
v=pa.mask.qa
printf '<%s>\n' "${v//!(mask)/_}"
