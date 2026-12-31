shopt -s dotglob
a=(ba aaa 'x y')
set -- '' 'a*' 'x y'
n=1
b=("$(printf '[%s]' pred/[ab]?.*_ "${a[1]//a/<&>}")" "${@:1:2}")
(( ${#b[@]} > $((((5 != n) * ${u:-$((n % 3))}))) ))
