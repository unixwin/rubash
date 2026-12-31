shopt -s nullglob
n=4
a=('a b' '' aba)
for i in d/[ab]?.* $((n & 3)) ${a[*]: -1:1}; do printf '<%s>\n' "$i"; done
