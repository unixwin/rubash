shopt -s dotglob
g='[!x]*'
printf '[%s]' d/*/$(printf %s "$g").txt d/z?.txt > >(cat)
