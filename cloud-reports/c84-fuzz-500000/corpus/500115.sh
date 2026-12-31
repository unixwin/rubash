x='aba'
shopt -s globstar
n=5
set -- 'a b' '' ba
printf '<%s>\n' "${x: -1:$(($((0))))}" d/**/[ab]$((n % 2 + 1)).txt "$*"
