x=4
v=$(( x = x-- ? x++ : --x ))
printf 'v=%s x=%s\n' "${v}" "${x}"
