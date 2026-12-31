shopt -s extglob
v=preheat
printf '<%s>\n' "${v#?(pre)}"
