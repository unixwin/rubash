b=4 i=2
if (( b&=~(1<<i--) )); then
    branch=yes
else
    branch=no
fi
printf '%s i=%s b=%s\n' "$branch" "${i}" "${b}"
