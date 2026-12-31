x='a b a'
g='a?'
shopt -s globstar
n=2
s=$(printf '%s\n' ${x:+d/$g.txt} d/**/[ab]$((n % 2 + 1)).*)
printf '%s\n' "${s//a/_}"
