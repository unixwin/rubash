x='abBA'
p='?'
shopt -s dotglob
printf '<%s>\n' "$(printf '<%s>\n' "${x#$p}" d/*/${u:-a*}.?xt)" d/a*.?xt
