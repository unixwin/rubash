shopt -s extglob
mkdir tea jam
: >tea/red >tea/green >jam/red
set -- @(tea/red|jam/red)
printf '%s\n' "$#"
printf '<%s>\n' "$@"
