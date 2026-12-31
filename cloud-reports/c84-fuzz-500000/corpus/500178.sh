a=('a b' '' aba)
n=2
for i in ${a[$((${u:-4} % 3))%3]} $(($(($((4 + 1)) % 3)) + 1)) $((($(printf %s $((4 + 1))) + n))); do printf '<%s>\n' "$i"; done
