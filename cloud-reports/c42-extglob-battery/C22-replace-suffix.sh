shopt -s extglob
v=notes.txt.old.gz
printf '<%s>\n' "${v/%+(.@(gz|old))/!}"
