x='abBA'
n=1
shopt -s nocaseglob
g='[ab]?'
a=(A 'b c' a)
b=("${x/#a/$(((n > 0) * 2))}" d/$(printf %s "$g").*)
(( ${#b[@]} > $(($((${#a[0]} % 3)) + 1)) ))
