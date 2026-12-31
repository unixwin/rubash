shopt -s dotglob
x='aba'
a=('' 'a*' 'a:a')
n=4
for i in d/[!b]** "${x%%a*}" $((${#a[0]} * (n == ${#x}))); do printf '<%s>\n' "$i"; done
