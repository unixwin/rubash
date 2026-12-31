a=(A 'b c' a)
n=3
shopt -s globstar
printf '%s:' "$(printf '%s\n' ${u:-$((${#a[*]} & 3))} ${a[$(($(printf %s $((n))) & 3))%3]} $((((5 + 2) > (n & 5)))))" d/**/{a,b}* >&2
