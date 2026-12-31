set -- a bb aba
x='a:b:c'
n=2
b=($@ ${@:1:2} $((${#x} + (n?n:n))))
printf '%s\n' "${#b[@]}" "${b[@]}"
