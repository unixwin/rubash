x='aba'
a=('' 'a*' 'a:a')
shopt -s globstar
b=("$(cat <(printf '%s:' ${x#a*} "${#a[@]}" "${a[@]/#a/X}"))" d/**/${u:-a*})
(( ${#b[@]} > $((((3 + ${#a[0]}) + 1) & 3)) ))
