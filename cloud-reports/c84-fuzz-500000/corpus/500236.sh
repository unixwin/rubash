a=('' 'a*' 'a:a')
shopt -s nullglob
g='*'
x='Az ab'
b=(${a[1]:-$(cat <(printf '%s:' d/*/$g* ${x}))} "${a[*]}")
printf '%s\n' "${#b[@]}" "${b[@]}"
