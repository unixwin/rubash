k=3 x=9
(( --k ? (x=k++) : (x=k--) ))
rc=$?
printf 'rc=%s k=%s x=%s\n' "${rc}" "${k}" "${x}"
