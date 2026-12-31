x='a  B'
shopt -s nullglob
n=5
a=(A 'b c' a)
printf '[%s]' ${x//?/$(($(printf %s $((${u:-5} % 3))) * 2))} d/{a,b}*.txt $((((n?${u:-2}:${#a[@]}) | n) & 3))
