flag=0 count=1
trapval='++count, trapval'
(( (flag++ && trapval) || (count+=flag) ))
printf '%s %s\n' "$flag" "$count"
