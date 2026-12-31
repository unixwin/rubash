shopt -s globstar
set -- a bb aba
s=$(printf '<%s>\n' "${u-d/**/[!b]*}" $@)
printf '%s\n' "${s//a/_}"
