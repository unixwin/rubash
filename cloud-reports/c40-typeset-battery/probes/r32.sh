# Address readonly scalar storage as element zero during unset
declare -r cell=value
unset 'cell[0]'
echo "$?:${cell-gone}"
