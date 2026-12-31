n=3
for i in $((${u:-$(($((n + 1)) & 3))})) d/*/[ab]$(((n * 4) % 2 + 1))*; do printf '<%s>\n' "$i"; done
