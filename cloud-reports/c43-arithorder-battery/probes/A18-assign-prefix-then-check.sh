n=0 old=4
if (( (old=n++) || (old=++n) )); then
    branch=yes
else
    branch=no
fi
printf '%s old=%s n=%s\n' "$branch" "${old}" "${n}"
