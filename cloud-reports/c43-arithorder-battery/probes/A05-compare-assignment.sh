x=3 y=1
if (( (y+=x++) < x )); then
    branch=yes
else
    branch=no
fi
printf '%s x=%s y=%s\n' "$branch" "${x}" "${y}"
