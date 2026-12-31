shopt -s extglob
: >zed >zebra >emu >eel >' yak' >2
set -- !(z*|eel)
printf '%s\n' "$#"
printf '<%s>\n' "$@"
