shopt -s nullglob
g='z*'
n=4
x='a:b:c'
a=(ba aaa 'x y')
b=(d/*/a** d/$(printf %s "$g")*)
(( ${#b[@]} > $(((n?${#x}:${#a[1]}) & 3)) ))
