shopt -s globstar
x=''
r=x
shopt -s dotglob
set -- "$(printf '%s\n' d/${u:-[!b]*}.* d/**/?[12].* ${!r})" d/*/${u:-.*}.?xt
printf '%s\n' "$#" "$@"
