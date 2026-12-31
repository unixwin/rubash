shopt -s extglob
shopt -s globstar
mkdir -p j/s k/a n
: >j/f >j/s/g >k/a/b >n/v
set -- @(j|k)/**/?
printf '%s\n' "$#"
printf '<%s>\n' "$@"
