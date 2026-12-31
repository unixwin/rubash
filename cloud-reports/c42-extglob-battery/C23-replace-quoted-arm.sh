shopt -s extglob
v='ac*acdc'
printf '<%s>\n' "${v//@("ac*"|dc)/-}"
