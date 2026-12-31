a=('a b' '' aba)
n=4
for i in L"${#a[@]}"R "${a[$(((n > ${u:-1}) & 3))%3]}"; do printf '<%s>\n' "$i"; done
