x='a b a'
n=2
for i in ${x/?/<&>} $((((${u:-2} | ${u:-4})?n:4) + 1)); do printf '<%s>\n' "$i"; done
