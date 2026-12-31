i=4 seed='i--' ind=seed
declare -n via=ind
(( result=via+via ))
printf '%s %s %s %s\n' "$result" "$i" "$seed" "$ind"
