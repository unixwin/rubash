set -- '' 'a*' 'x y'
shopt -s nullglob
g='*'
printf '%s:' "${v:-${2:-x}}" d/$(printf %s "$g") "$(((5 & (5 < 3)) & 3))"
