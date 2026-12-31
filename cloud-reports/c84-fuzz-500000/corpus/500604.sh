shopt -s nocaseglob
a=('' 'a*' 'a:a')
n=3
printf '[%s]' d/${u:-z?}.?xt "${a[@]: -1:1}" "$((($(printf %s $((n + 1)))?${u:-1}:2) & 3))" >&2
