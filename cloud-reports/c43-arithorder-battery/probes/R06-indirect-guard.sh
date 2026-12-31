i=0 gate='i++' work='i+=7' plan='gate && work'
v=$(( plan || plan ))
printf 'v=%s i=%s plan=%s\n' "${v}" "${i}" "${plan}"
