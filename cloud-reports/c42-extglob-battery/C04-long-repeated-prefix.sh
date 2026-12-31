shopt -s extglob
v=taptaptide
printf '<%s>\n' "${v##*(tap|ti)}"
