x='aba'
n=2
shopt -s nocaseglob
set -- A 'ab c' a
a=(A 'b c' a)
b=(${x:+$((((n < 1) - $(printf %s $((${u:-4} % 3)))) % 3))} "$((($((2 * 2)) + $(printf %s $((n + 1)))) & 3))" d/?$(($(printf %s $((${#@} & 3))) % 2 + 1)))
(( ${#b[@]} > $((${#a[0]} * 2)) ))
