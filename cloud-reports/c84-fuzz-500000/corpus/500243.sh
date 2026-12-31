shopt -s nocaseglob
x='Az ab'
a=('' 'a*' 'a:a')
g='[!x]*'
b=(d/*/a*$(($(printf %s $((1 & 3))) % 2 + 1)) "$(((${#x} + $(printf %s $((${#a[@]} + 1)))) % 3))" d/$g.?xt)
printf '%s\n' "${#b[@]}" "${b[@]}"
