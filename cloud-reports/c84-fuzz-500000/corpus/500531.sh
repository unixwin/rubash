shopt -s nocaseglob
g='z*'
n=4
x='abBA'
for i in "$(cat <(printf '%s\n' "$(printf '%s\n' d/$(printf %s "$g").txt "$((((${u:-4} == n) == (n & ${u:-5})) * 2))")" d/*/${u:-a' '*}* $((2))))" "${x: -1:2}" $((${u:-$(((${u:-5} & n)))} + 1)); do printf '<%s>\n' "$i"; done
