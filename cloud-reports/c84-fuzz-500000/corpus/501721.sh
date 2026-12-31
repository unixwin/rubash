a=(ba aaa 'x y')
shopt -s globstar
g='[ab]?'
shopt -s nullglob
b=(${a[1]/[ab]/$(($(printf %s $((5 * 2))) % 3))} d/**/$(printf %s "$g").txt d/[!b]**)
(( ${#b[@]} > $((${u:-3} * 2)) ))
