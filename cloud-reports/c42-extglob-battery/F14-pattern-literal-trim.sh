shopt -u extglob
v='@(say|tell)more'
printf '%s\n' "${v##@(say|tell)}"
