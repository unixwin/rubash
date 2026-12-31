shopt -s nocaseglob
a=('' 'a*' 'a:a')
x='a*b?'
r=x
n=1
b=(d/a*$(($(printf %s $((${#a[0]} * 2))) % 2 + 1)).* "${!r}")
(( ${#b[@]} > $((((3 | ${u:-3})?n:3))) ))
