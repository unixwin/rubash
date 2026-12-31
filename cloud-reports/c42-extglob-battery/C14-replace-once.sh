shopt -s extglob
v=bat-batter-bat
printf '<%s>\n' "${v/@(bat|batter)/X}"
