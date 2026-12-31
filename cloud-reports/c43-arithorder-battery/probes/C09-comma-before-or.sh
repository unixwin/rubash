n=0 seen=2
v=$(( n++, n-- || ++seen, n || seen-- ))
printf 'v=%s n=%s seen=%s\n' "${v}" "${n}" "${seen}"
