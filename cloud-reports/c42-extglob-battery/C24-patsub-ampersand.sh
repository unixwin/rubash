shopt -s extglob
shopt -s patsub_replacement
v=it45is69
printf '<%s>\n' "${v//+([0-9])/[&]}"
