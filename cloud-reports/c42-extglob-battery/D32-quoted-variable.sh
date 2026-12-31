shopt -s extglob
: >tea >team >teal >test
p='tea?(l|m)'
set -- "$p"
printf '%s\n' "$#"
printf '<%s>\n' "$@"
