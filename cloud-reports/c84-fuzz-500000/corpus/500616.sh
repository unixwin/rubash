a=('' 'a*' 'a:a')
x='a:b:c'
n=2
shopt -s globstar
g='a*'
set -- "${a[@]@U}" "${x/%[ab]/$((n * 2))}" d/**/$g.?xt
printf '%s\n' "$#" "$@"
