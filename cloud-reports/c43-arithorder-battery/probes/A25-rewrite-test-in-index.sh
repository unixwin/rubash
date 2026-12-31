i=1 a=(3 0 4)
if (( (x=a[i++]) || (x=a[i--]) )); then
    branch=yes
else
    branch=no
fi
printf '%s i=%s x=%s\n' "$branch" "${i}" "${x}"
