shopt -s extglob
: >'x?' >'x*' >xz >q
set -- @("x?"|q)
printf '%s\n' "$#"
printf '<%s>\n' "$@"
