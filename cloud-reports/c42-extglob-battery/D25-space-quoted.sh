shopt -s extglob
: >'oak wood' >oakwood >yew >'oak woodx'
set -- @("oak wood"|yew)
printf '%s\n' "$#"
printf '<%s>\n' "$@"
