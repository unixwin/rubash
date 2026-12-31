x=5 j=1
if (( n=x/j++, x-=n )); then
    branch=yes
else
    branch=no
fi
printf '%s x=%s j=%s n=%s\n' "$branch" "${x}" "${j}" "${n}"
