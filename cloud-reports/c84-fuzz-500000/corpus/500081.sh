x='a  B'
r=x
g='*'
shopt -s nocaseglob
printf '[%s]' "${!r}" d/*/$(printf %s "$g").?xt d/${u:-.*}.?xt
