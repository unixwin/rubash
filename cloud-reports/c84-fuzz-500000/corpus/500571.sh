x='a*b?'
shopt -s nocaseglob
g='z*'
a=(ba aaa 'x y')
b=(aa"${x:-d/$(printf %s "$g").?xt}"_:$# "${a[$(($((0 % 3)) % 3))%3]}" "${x: -1:$((${#a[1]}))}")
(( ${#b[@]} > $((4 & 3)) ))
