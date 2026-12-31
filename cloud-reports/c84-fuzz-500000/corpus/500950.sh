shopt -s globstar
g='*'
a=(A 'b c' a)
n=2
shopt -s dotglob
b=("$(printf '%s:' d/**/$(printf %s "$g")* ${a[$(($((n + 1))))%3]} $((${u:-$((n * 2))} * 2)))" d/${u:-a' '*}.txt "${a[$((${u:-$((${u:-5} * 2))}))%3]}")
(( ${#b[@]} > $((${u:-$((1 % 3))} % 3)) ))
