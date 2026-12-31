set -- a bb aba
shopt -s globstar
x='abBA'
r=x
for i in "${@//a/B}" d/**/${u:-[ab]?}.* ${!r} $((${#@} * ${u:-2})); do printf '<%s>\n' "$i"; done
