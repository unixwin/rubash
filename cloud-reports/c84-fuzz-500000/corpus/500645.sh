set -- A 'ab c' a
x='a/a.b'
a=('' 'a*' 'a:a')
shopt -s nullglob
g='z*'
cat <(printf '<%s>\n' "${@: -2}" "${#x}" $((${#a[0]} - ${u:-3}))) <(printf '<%s>\n' "${#a[*]}" d/$(printf %s "$g").txt "${a[@]/a/<&>}")
