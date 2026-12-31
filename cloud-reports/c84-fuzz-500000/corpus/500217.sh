x='a/a.b'
r=x
shopt -s globstar
g='?'
shopt -s dotglob
a=(ba aaa 'x y')
printf '<%s>\n' $(cat < <(printf '[%s]' "${!r}" d/**/$(printf %s "$g").txt)) d/[!b]*.?xt "${a[@]//a/X}" >&2
