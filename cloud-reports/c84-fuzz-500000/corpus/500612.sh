a=(A 'b c' a)
set -- pred/${u:-a' '*}.txt_ "${a[@]//[ab]/}" $((${#a[*]} * ${u:-1}))
printf '%s\n' "$#" "$@"
