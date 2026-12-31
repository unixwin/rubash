x='a b a'
shopt -s dotglob
set -- "${x/#[ab]/$(($(printf %s $((1 * 2)))))}" d/${u:-*}*
printf '%s\n' "$#" "$@"
