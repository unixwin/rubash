a=('' 'a*' 'a:a')
x=''
r=x
for i in "${v:-$(cat < <(printf '<%s>\n' "${v:-${a[@]%*a}}" "$(($(printf %s $(($(printf %s $((5 + 1))) & 3))) & 3))" $(($(printf %s $((${u:-3} * 2))) % 3))))}" "${!r}" "${a[@]//[ab]/<&>}"; do printf '<%s>\n' "$i"; done
