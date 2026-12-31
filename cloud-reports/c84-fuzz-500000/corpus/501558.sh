shopt -s globstar
a=(A 'b c' a)
set -- A 'ab c' a
n=1
p='[aB]'
x='abBA'
r=x
set -- $(printf '%s:' "$(printf '%s:' d/**/[ab]$(($(printf %s $((4))) % 2 + 1)) ${a[$((${u:-4} * 2))%3]} "${#a[@]}")" "$((((${#@} == ${#@})?5:n)))" "${a[1]/a/X}") "${a[@]//$p/X}" ${!r}
printf '%s\n' "$#" "$@"
