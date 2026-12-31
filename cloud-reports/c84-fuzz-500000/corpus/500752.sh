x='a  B'
shopt -s dotglob
g='*'
shopt -s globstar
cat <(cat <(printf '%s:' ${v:-$(printf '%s:' "${x}" d/*/$(printf %s "$g").txt d/**/?$((${u:-1} % 2 + 1)).*)} d/${u:-{a,b}*}.txt))
