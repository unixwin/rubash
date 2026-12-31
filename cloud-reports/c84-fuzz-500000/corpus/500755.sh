x='aba'
r=x
a=('' 'a*' 'a:a')
for i in "${x}" "${!r}" "${a[@],,}" $((${#x} * ${#a[*]})); do printf '<%s>\n' "$i"; done
