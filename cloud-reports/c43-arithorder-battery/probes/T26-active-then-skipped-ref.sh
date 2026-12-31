n=1 action='n-- ? ++seen : --seen' seen=5
v=$(( action ? action : (seen=0) ))
printf 'v=%s n=%s seen=%s action=%s\n' "${v}" "${n}" "${seen}" "${action}"
