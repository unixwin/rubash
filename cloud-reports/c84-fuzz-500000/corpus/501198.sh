x='a:b:c'
n=5
a=(A 'b c' a)
for i in "${#x}" "$(($(($(printf %s $((n))) % 3))))" "${a[@]/%[ab]/X}"; do printf '<%s>\n' "$i"; done
