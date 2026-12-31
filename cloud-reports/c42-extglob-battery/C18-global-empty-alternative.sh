shopt -s extglob
v=pep
printf '<%s>\n' "${v//@(p|)/_}"
