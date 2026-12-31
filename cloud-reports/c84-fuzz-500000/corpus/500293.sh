set -- a bb aba
x='a  B'
for i in "$(cat <(printf '<%s>\n' "${#@}" d/${u:-*}*))" "${x/%a/X}"; do printf '<%s>\n' "$i"; done
