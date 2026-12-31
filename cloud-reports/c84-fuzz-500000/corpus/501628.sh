shopt -s globstar
g='z*'
shopt -s dotglob
cat <(printf '<%s>\n' d/**/$(printf %s "$g") d/*/$g*)
