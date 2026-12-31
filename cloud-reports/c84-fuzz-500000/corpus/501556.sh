a=(A 'b c' a)
shopt -s dotglob
for i in "${v:-${a[@]@Q}}" d/*/${u:-z?} "$((5 * 2))"; do printf '<%s>\n' "$i"; done
