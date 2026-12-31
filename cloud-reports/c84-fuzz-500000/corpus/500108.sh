x='a*b?'
shopt -s nullglob
g='[!x]*'
shopt -s dotglob
r=x
cat < <(printf '[%s]' $(printf '<%s>\n' a"${x##a*}"_ d/$(printf %s "$g")* d/*/[ab]?.?xt) "${!r}" d/$g)
