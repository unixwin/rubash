shopt -s globstar
g='[!x]*'
shopt -s dotglob
s=$(printf '[%s]' d/**/$(printf %s "$g")* d/?[12]*)
printf '%s\n' "${s//a/_}"
