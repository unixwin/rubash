shopt -s dotglob
x='a/a.b'
a=(A 'b c' a)
cat <(printf '%s\n' "$((${u:-5} & 3))" d/*/[!b]*) <(printf '%s:' "${x: $(((${#a[@]}?4:0) % 3)):$(($((${#x} + 1)) % 3))}" "${x##[aA]?}")
