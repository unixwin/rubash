shopt -u extglob
p='*(x)'
for v in x xx '(x)' 'q(x)'
do
    case $v in $p) printf M ;; *) printf . ;; esac
done
