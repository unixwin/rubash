shopt -s extglob
p='+(ti?(c)|tac)'
v=tictaccat
printf '<%s>\n' "${v##"$p"}"
