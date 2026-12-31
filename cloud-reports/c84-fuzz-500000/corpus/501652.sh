x='abBA'
g='?'
set -- A 'ab c' a
n=5
shopt -s dotglob
cat <(printf '%s\n' "${x:+${x#a*}}" d/$g.?xt $((${#@} - (n?${u:-4}:0)))) <(printf '<%s>\n' d/*/.*.* d/${u:-?[12]}*)
