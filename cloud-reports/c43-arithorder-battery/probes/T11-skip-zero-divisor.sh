n=0 acc=9
(( n++ ? (acc/=0) : (acc-=n) ))
rc=$?
printf 'rc=%s n=%s acc=%s\n' "${rc}" "${n}" "${acc}"
