shopt -s dotglob
g='*'
a=('' 'a*' 'a:a')
n=1
s=$(printf '[%s]' ad/*/$(printf %s "$g"):$# "${a[@]: $((${u:-$((${#a[0]} + 1))} + 1)):$(((${u:-5} - n)))}" $(($(($(printf %s $((3 + 1))))))))
printf '%s\n' "${s//a/_}"
