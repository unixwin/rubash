x=3 y=2 ref='x=y--'
if (( x=ref-x )); then
    branch=yes
else
    branch=no
fi
printf '%s x=%s y=%s ref=%s\n' "$branch" "${x}" "${y}" "${ref}"
