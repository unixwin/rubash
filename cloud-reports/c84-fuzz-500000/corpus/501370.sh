x='a b a'
a=(A 'b c' a)
set -- 'a b' '' ba
n=5
for i in $(cat <(printf '[%s]' "${x: $(((${u:-4} < ${u:-2}) + 1)):1}" d/?$(((${#a[1]} + 3) % 2 + 1)).txt) <(printf '<%s>\n' ${#@} "${a[*]: -1:$((${#x} + 1))}")) "$((n + 1))" "${x^^[ab]}"; do printf '<%s>\n' "$i"; done
