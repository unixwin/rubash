n=0 p='++n' q='n+=6' route='n++ ? p : q'
v=$(( route+route ))
printf 'v=%s n=%s route=%s\n' "${v}" "${n}" "${route}"
