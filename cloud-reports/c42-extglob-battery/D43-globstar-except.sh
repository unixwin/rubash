shopt -s extglob
shopt -s globstar
mkdir -p x/y
: >red >x/red >x/tan >x/y/blue
set -- **/!(red)
printf '%s\n' "$#"
printf '<%s>\n' "$@"
