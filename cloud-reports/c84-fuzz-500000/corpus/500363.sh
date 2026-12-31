x='a*b?'
shopt -s globstar
a=('' 'a*' 'a:a')
for i in "$(printf '%s:' "$((${u:-$((${#x} & 3))} + 1))" d/**/${u:-z?} "$(((${u:-2} ^ ${u:-$((4 + 1))})))")" "${a[$((${u:-4}))%3]}"; do printf '<%s>\n' "$i"; done
