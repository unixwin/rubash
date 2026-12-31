n=1
if (( a=--n )); then
    b=7
elif (( b=n++ + a )); then
    a=8
else
    (( a+=n ))
fi
printf '%s %s %s\n' "$a" "$b" "$n"
