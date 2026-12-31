x=3 y=4
if (( ok=x++ == --y )); then
    branch=yes
else
    branch=no
fi
printf '%s ok=%s x=%s y=%s\n' "$branch" "${ok}" "${x}" "${y}"
