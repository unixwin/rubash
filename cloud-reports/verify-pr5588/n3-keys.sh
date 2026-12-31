a=([9]=nine [2]=two)
IFS=:
printf 'keys=[%s]\n' "${!a[*]}"
printf 'key=[%s]\n' "${!a[@]}"
