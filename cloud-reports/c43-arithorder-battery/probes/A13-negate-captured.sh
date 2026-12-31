x=3 y=3
if (( !(diff=x++-y--) )); then
    branch=yes
else
    branch=no
fi
printf '%s diff=%s x=%s y=%s\n' "$branch" "${diff}" "${x}" "${y}"
