x=1 y=0
if (( (y=--x) ? (x=9) : (y=x++) )); then
    branch=yes
else
    branch=no
fi
printf '%s x=%s y=%s\n' "$branch" "${x}" "${y}"
