x='aba'
r=x
shopt -s globstar
g='[ab]?'
a=('' 'a*' 'a:a')
for i in $(printf '%s:' "${!r}" d/**/$(printf %s "$g").*) "${a[@]//a/<&>}" d/**/$(printf %s "$g").?xt; do printf '<%s>\n' "$i"; done
