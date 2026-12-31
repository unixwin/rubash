shopt -u assoc_expand_once
declare -A jar
key=plum
jar[plum]=3
let 'jar[$key]++'
echo "${jar[plum]}"
