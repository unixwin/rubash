p=1 q=0 r=2
if (( q=p-- || (r+=p) )); then
    branch=yes
else
    branch=no
fi
printf '%s p=%s q=%s r=%s\n' "$branch" "${p}" "${q}" "${r}"
