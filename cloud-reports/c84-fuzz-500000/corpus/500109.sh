a=('' 'a*' 'a:a')
shopt -s dotglob
shopt -s globstar
g='[ab]?'
set -- "${a[1]:-${u-d/a*.txt}}" d/**/$(printf %s "$g")
printf '%s\n' "$#" "$@"
