set -- 'a b' '' ba
x='a b a'
r=x
shopt -s globstar
g='a?'
a=(A 'b c' a)
printf '[%s]' "${@: -2}" "${!r}" d/**/$g.txt $((${#@} - (${#x} > ${#a[@]}))) > >(cat)
