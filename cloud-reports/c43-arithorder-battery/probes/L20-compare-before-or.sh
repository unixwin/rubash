x=2 j=2
v=$(( x++ != --j || (x+=j) ))
printf 'v=%s x=%s j=%s\n' "${v}" "${x}" "${j}"
