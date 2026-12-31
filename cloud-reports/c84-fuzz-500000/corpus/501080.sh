n=3
shopt -s nocaseglob
for i in "$(($(printf %s $((${u:-$((n))} * 2))) % 3))" d/${u:-a' '*}.*; do printf '<%s>\n' "$i"; done
