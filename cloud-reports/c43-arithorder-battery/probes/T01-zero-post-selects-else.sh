n=0 mark=6
v=$(( n++ ? (mark+=40) : (mark+=n) ))
printf 'v=%s n=%s mark=%s\n' "${v}" "${n}" "${mark}"
