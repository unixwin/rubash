shopt -s extglob
v=08891rpm
printf '<%s>\n' "${v##+([0-9])}"
