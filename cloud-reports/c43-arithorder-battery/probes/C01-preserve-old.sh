i=3
v=$(( old=i++, delta=++i-old, i-=delta ))
printf 'v=%s i=%s old=%s delta=%s\n' "${v}" "${i}" "${old}" "${delta}"
