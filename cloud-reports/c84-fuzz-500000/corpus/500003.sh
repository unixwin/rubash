x='a  B'
a=('' 'a*' 'a:a')
shopt -s globstar
n=5
printf '<%s>\n' "${x:-L"${a[@]//?/<&>}"R}" d/**/[ab]$(((${#x} - n) % 2 + 1)).?xt "${a[@]^^}" >&2
