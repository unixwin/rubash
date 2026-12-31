x='a:b:c'
set -- '' 'a*' 'x y'
s=$(printf '<%s>\n' "${w:=${v:-$(($(printf %s $(((2 | ${#x}) & 3))) * 2))}}" ${#@} "$*")
printf '%s\n' "${s//a/_}"
