shopt -s nocaseglob
cat <(printf '<%s>\n' d/[ab]$((4 % 2 + 1)) d/a*.txt)
