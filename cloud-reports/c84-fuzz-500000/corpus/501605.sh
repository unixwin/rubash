a=('a b' '' aba)
set -- a bb aba
for i in "${v:-${a[$((${u:-$((${#a[@]}))} & 3))%3]}}" d/*/[ab]$((1 % 2 + 1)) $@; do printf '<%s>\n' "$i"; done
