shopt -s extglob
v=dodd
printf '<%s>\n' "${v//@(|d)/_}"
