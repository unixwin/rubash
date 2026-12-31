a=('' 'a*' 'a:a')
shopt -s nullglob
for i in ${v:-${a[$(($(printf %s $((${u:-4}))) % 3))%3]}} d/${u:-a' '*}.* "${a[$((${u:-5} + 1))%3]}"; do printf '<%s>\n' "$i"; done
