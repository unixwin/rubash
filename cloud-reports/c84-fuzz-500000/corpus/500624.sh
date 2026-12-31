a=(A 'b c' a)
n=2
shopt -s globstar
for i in preL"${a[1]/#a/${n:-Z}}"R_ "$((n))" d/**/a*$((n % 2 + 1))*; do printf '<%s>\n' "$i"; done
