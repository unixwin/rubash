a=(A 'b c' a)
shopt -s nullglob
g='a*'
b=("${a[*]//a/}" d/*/$(printf %s "$g").txt)
(( ${#b[@]} > $((${#a[*]} * 2)) ))
