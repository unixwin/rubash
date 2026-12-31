n=-1 mark=3
v=$(( ++n ? mark++ : --mark ))
printf 'v=%s n=%s mark=%s\n' "${v}" "${n}" "${mark}"
