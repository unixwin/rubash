k=0 r=7
if (( r=k++ )); then
    branch=yes
else
    branch=no
fi
printf '%s k=%s r=%s\n' "$branch" "${k}" "${r}"
