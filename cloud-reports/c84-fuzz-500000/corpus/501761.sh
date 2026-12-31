a=('' 'a*' 'a:a')
n=1
shopt -s nocaseglob
b=("${a[@]: $(((${u:-1} ^ n) % 3)):2}" d/z? d/*/[!b]*.*)
printf '%s\n' "${#b[@]}" "${b[@]}"
