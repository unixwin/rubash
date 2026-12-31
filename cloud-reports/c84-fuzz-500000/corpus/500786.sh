shopt -s nocaseglob
g='z*'
shopt -s dotglob
s=$(printf '<%s>\n' d/*/$(printf %s "$g").txt d/*/${u:-?[12]}.txt)
printf '%s\n' "${s//a/_}"
