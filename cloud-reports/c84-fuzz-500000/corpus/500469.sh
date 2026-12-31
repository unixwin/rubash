a=('' 'a*' 'a:a')
shopt -s dotglob
printf '[%s]' "$(printf '%s\n' "$((3 & 3))" "${a[@]^a}")" d/*/{a,b}** >&2
