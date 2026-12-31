shopt -s nocaseglob
g='z*'
x='abBA'
a=(ba aaa 'x y')
printf '[%s]' prepred/*/$g*:$#R ${x/#a/X} $((${#a[1]} + $(printf %s $((${u:-2} * 2)))))
