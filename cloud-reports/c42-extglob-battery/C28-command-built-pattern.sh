shopt -s extglob
v=px19py
printf '<%s>\n' "${v/$(printf 'p@(x|y)')/!}"
