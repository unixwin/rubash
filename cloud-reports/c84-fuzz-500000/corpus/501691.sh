set -- A 'ab c' a
x='abBA'
a=(A 'b c' a)
shopt -s dotglob
cat <(printf '%s:' $(printf '<%s>\n' "$(printf '%s\n' ${2:-x} d/?[12].txt)" "${x: -1:1}" $(($(printf %s $((4 + 1))) * 2))) "${a[@]##[aA]?}" d/${u:-a' '*}.txt) <(printf '<%s>\n' ${x#*a} "${x/%[ab]/X}")
