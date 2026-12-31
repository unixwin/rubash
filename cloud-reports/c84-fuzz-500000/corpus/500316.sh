a=('' 'a*' 'a:a')
n=4
shopt -s nocaseglob
cat <(printf '%s\n' "$((2 + 1))" "${a[@]: 1:$((n % 3))}" d/z?.?xt)
