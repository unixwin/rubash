rows=(base)
mapfile -t -O 1 rows < <(printf 'alpha\nbeta\n')
printf '%s+' "${rows[@]}"
