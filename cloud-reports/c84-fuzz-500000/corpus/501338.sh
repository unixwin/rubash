set -- A 'ab c' a
shopt -s nocaseglob
printf '<%s>\n' ${v:-$((${u:-$(((${#@} ^ ${u:-3}) + 1))} + 1))} d/${u:-[!b]*}*
