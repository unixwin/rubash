x=''
set -- A 'ab c' a
shopt -s globstar
g='*'
for i in "${x:+${v:-$((${#@} + 1))}}" d/**/$g.txt; do printf '<%s>\n' "$i"; done
