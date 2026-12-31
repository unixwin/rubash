x=4
if (( x=(x-=1)-x )); then
    branch=yes
else
    branch=no
fi
printf '%s x=%s\n' "$branch" "${x}"
