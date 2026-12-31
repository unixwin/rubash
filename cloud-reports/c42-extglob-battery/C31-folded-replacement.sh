shopt -s extglob
shopt -s nocasematch
v=iNiT+Init
printf '<%s>\n' "${v//@(init|stop)/go}"
