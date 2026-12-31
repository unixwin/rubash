i=1
if let 'x=i--' 'y=x-i-1'; then
    (( i+=9 ))
else
    (( i+=x ))
fi
printf '%s %s %s\n' "$i" "$x" "$y"
