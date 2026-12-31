shopt -s dotglob
g='[ab]?'
set -- '' 'a*' 'x y'
shopt -s nocaseglob
n=4
cat <(printf '%s\n' d/$g* ${#@} d/${u:-[ab]?} $((${#@} - n)))
