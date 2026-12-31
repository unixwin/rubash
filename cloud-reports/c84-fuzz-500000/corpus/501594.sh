x='a/a.b'
cat <(printf '%s\n' "${x#a*}" "$((${u:-4} * 2))")
