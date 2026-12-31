shopt -s nullglob
n=4
x='a  B'
cat < <(printf '%s:' d/*/[!b]*.txt "$(($((${u:-$((n % 3))} * 2)) % 3))" "${x,,}")
