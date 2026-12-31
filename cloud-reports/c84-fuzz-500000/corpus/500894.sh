x='a/a.b'
printf '%s:' a"${x/?/}":$# "${#x}" $((3 * 2)) > >(cat)
