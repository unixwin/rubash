a=('a b' '' aba)
p='a*'
for i in ${a[@]/#$p/${n:-Z}} "$((${u:-$((${#a[0]} * 2))} + 1))"; do printf '<%s>\n' "$i"; done
