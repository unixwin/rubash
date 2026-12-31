shopt -s extglob
v='rn-rn-rx!'
printf '<%s>\n' "${v##+(@(rn|rv)-)?(rx)}"
