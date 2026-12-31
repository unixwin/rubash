x=3 i=0
if (( (x+=i++) == (x-=++i) )); then
    branch=yes
else
    branch=no
fi
printf '%s x=%s i=%s\n' "$branch" "${x}" "${i}"
