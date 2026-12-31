x='a:b:c'
shopt -s nullglob
g='*'
set -- 'a b' '' ba
a=('' 'a*' 'a:a')
b=(prepre"${x:-d/*/$(printf %s "$g")*}":$#:$# "$*" "${a[@]^a}")
(( ${#b[@]} > $((0 * 2)) ))
