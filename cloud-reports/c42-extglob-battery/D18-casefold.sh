shopt -s extglob
shopt -s nocaseglob
: >ICE >ice >Ice >Nice >ICe2
set -- @(ice|Nice)
printf '%s\n' "$#"
printf '<%s>\n' "$@"
