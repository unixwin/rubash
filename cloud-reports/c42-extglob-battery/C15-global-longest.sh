shopt -s extglob
v=batter-bat-battery
printf '<%s>\n' "${v//@(bat|batter)/X}"
