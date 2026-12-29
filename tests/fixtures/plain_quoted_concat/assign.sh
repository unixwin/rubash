a=A b=B; x="a$a$b"; echo "[$x]"; x="1$x"; echo "[$x]"; y="p$x" z="q$y"; echo "$y|$z"
declare -i n; n="2$a"; echo $n
set -a; x2="v$a"; set +a; env | grep "^x2="
for i in 1 2 3; do eval "o_$i=v$i"; done; echo "$o_1$o_2$o_3"
q=x; eval "$q=(a b)"; echo "${x[1]}"; eval "y3=($q$q)"; echo "${y3[0]}"
readonly k=1; k="x$a"; echo after
