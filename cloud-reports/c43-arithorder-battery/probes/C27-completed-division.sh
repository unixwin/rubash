x=2 y=9
(( x++, y/=x-2, ++x ))
printf '%s %s %s\n' "$?" "$x" "$y"
