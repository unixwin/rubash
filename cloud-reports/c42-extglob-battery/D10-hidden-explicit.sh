shopt -s extglob
: >.ash >.log >.pine >pine
set -- .!(log)
printf '%s\n' "$#"
printf '<%s>\n' "$@"
