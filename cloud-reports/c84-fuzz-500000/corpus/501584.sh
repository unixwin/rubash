x=''
n=3
shopt -s nocaseglob
g='?'
b=("$(printf '%s\n' "$(printf '%s:' ${x: 1:$(($((${#x} + 1))))} ${x@Q})" "$((n % 3))" d/$g.?xt > >(cat))" "$((n % 3))")
(( ${#b[@]} > $((2 + 1)) ))
