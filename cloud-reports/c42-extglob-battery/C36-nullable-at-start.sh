shopt -s extglob
v=mn
printf '<%s>\n' "${v/#@(n|)/_}"
