a=('a b' '' aba)
set -- 'a b' '' ba
g='a?'
n=1
printf '[%s]' "${u:-${a[$((${#@} * 2))%3]}}" d/$(printf %s "$g").txt "$(((${u:-2} | (${#a[@]} + n))))" > >(cat)
