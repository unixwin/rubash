v=$(trap 'echo captured-$?' EXIT; echo before; false)
printf '%s <%s>\n' "$?" "$v"
