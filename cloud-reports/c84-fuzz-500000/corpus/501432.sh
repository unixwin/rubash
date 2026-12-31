x=''
p='*a'
g='z*'
shopt -s nocaseglob
set -- L"${x/$p/X}":$# d/$(printf %s "$g") d/$g.txt
printf '%s\n' "$#" "$@"
