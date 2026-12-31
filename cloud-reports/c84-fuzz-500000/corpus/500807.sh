a=('a b' '' aba)
n=3
for i in "${a[1]: 1:1}" "${a[@]: -1:2}" ${a[$(((n?${u:-2}:2) % 3))%3]}; do printf '<%s>\n' "$i"; done
