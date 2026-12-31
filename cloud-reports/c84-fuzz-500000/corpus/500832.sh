set -- A 'ab c' a
a=('' 'a*' 'a:a')
n=1
shopt -s nocaseglob
set -- $(printf '%s:' "${@//a/B}" d/*/${u:-z?}* "${a[$(((4 + n)))%3]}") d/*.txt
printf '%s\n' "$#" "$@"
