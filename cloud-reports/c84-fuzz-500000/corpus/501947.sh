shopt -s dotglob
set -- a bb aba
s=$(printf '<%s>\n' d/${u:-{a,b}*}.* "$((${u:-$(((4 - ${#@}) * 2))} * 2))")
printf '%s\n' "${s//a/_}"
