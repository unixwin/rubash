set -E
trap 'echo error-$?' ERR
v=$(echo prefix; false)
printf 'caller=%s value=<%s>\n' "$?" "$v"
