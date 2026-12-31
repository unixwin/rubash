shopt -s nocaseglob
g='[!x]*'
n=4
a=('' 'a*' 'a:a')
cat <(cat <(printf '<%s>\n' d/$g* "$(((${u:-2} ^ n) + 1))" "${a[1]}"))
