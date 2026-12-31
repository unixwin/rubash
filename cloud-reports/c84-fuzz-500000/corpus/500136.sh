set -- A 'ab c' a
x=''
for i in $(cat <(printf '<%s>\n' d/z?.* "$*")) ${x: $((4 + 1)):2}; do printf '<%s>\n' "$i"; done
