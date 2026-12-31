shopt -u extglob
v=berrry
p='+(r)'
printf '%s\n' "${v//$p/_}"
