shopt -s nullglob
g='[!x]*'
x='a*b?'
printf '[%s]' "${v:-${v:-$(((0 + (${u:-2} ^ ${u:-2})) % 3))}}" d/$(printf %s "$g").?xt ${x//a/X} > >(cat)
