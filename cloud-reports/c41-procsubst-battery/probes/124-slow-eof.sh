mapfile -t a < <(printf 'w\n'; sleep .02; printf x)
printf '(%s)' "${a[@]}"
