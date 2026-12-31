x=2 y=9
(( x++, y=y/(x-3), ++x ))
printf '%s %s %s\n' "$?" "$x" "$y"
