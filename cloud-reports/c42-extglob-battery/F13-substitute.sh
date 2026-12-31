shopt -u extglob
v=abccba
printf '%s\n' "${v//+(b|c)/_}"
