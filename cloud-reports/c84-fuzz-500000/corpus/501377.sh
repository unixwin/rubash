a=('' 'a*' 'a:a')
shopt -s dotglob
g='?'
x='a b a'
cat <(printf '%s\n' ${v:-$(cat <(printf '[%s]' "${a[1]: -1:1}" d/$(printf %s "$g").txt "${x/a/${n:-Z}}"))} "${a[*]/#?/}" ${a[@]/a/${n:-Z}})
