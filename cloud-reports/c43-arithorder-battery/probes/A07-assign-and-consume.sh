n=2 sum=0
if (( (last=n--) && (sum+=last-n) )); then
    branch=yes
else
    branch=no
fi
printf '%s last=%s n=%s sum=%s\n' "$branch" "${last}" "${n}" "${sum}"
