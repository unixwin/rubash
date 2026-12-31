shopt -s extglob
v=abxb
printf '<%s>\n' "${v//?(b)/_}"
