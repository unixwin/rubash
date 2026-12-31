n=0 step='n+=3' testval=8
if (( testval=step-3 )); then
    branch=yes
else
    branch=no
fi
printf '%s n=%s step=%s testval=%s\n' "$branch" "${n}" "${step}" "${testval}"
