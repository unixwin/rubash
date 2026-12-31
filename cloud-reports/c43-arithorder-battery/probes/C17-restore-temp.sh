n=8 t=3
v=$(( (t=n, n=1, t++) * (n+=t, --n) ))
printf 'v=%s n=%s t=%s\n' "${v}" "${n}" "${t}"
