a=(A 'b c' a)
shopt -s dotglob
set -- a bb aba
n=4
b=(${w:=${a[1]@U}} d/[ab]?* $((${#@} - $(printf %s $((3 % 3))))))
(( ${#b[@]} > $(($((n % 3)) + 1)) ))
