m=0 n=2
(( a=(m++ || n--), b=(m++ && n--) ))
printf '%s%s:%s%s\n' "$a" "$b" "$m" "$n"
exit "$((m*10+n))"
