shopt -s nullglob
g='a?'
x=''
a=(A 'b c' a)
printf '%s\n' pred/*/$(printf %s "$g")*_ ${x/#a/} "${a[@]@Q}"
