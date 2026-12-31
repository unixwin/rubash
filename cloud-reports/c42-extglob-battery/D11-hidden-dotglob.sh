shopt -s extglob
shopt -s dotglob
: >.ash >.pine >pine >apple
set -- !(apple)
printf '%s\n' "$#"
printf '<%s>\n' "$@"
