a=(ba aaa 'x y')
set -- 'a b' '' ba
s=$(printf '<%s>\n' L$(printf '[%s]' "$(((${u:-1} | (0 & ${#a[1]}))))" "${a[@]%%a*}")_ "${@: -2}")
printf '%s\n' "${s//a/_}"
