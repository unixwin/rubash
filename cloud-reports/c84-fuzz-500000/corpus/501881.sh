x='a:b:c'
r=x
cat <(printf '<%s>\n' d/a*$(($(printf %s $((${u:-1} * 2))) % 2 + 1))* "${!r}")
