n=2 m=4
if [[ 'n+=m++' -gt 'm+=n' ]]; then
    (( n++ ))
else
    (( m-- ))
fi
printf '%s %s\n' "$n" "$m"
