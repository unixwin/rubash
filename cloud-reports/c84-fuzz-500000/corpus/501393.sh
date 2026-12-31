x='a:b:c'
a=('' 'a*' 'a:a')
for i in L"${x:+${#a[@]}}"R "$(($(printf %s $((${u:-1} + 1)))))" "${a[$((${#a[0]} * 2))%3]}"; do printf '<%s>\n' "$i"; done
