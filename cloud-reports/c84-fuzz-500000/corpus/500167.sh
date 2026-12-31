shopt -s dotglob
a=('a b' '' aba)
shopt -s nocaseglob
x='a*b?'
printf '%s:' "$(cat <(printf '%s:' "$(printf '%s\n' "$((($((2 + 1)) * $((3 & 3))) % 3))" d/*/${u:-?[12]} "${a[@]: 1:2}")" d/${u:-z?}.txt "${x#*a}"))" "${x%a*}" >&2
