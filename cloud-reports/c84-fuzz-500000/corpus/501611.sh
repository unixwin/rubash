x='a/a.b'
p='[aB]'
set -- '' 'a*' 'x y'
shopt -s nullglob
a=(A 'b c' a)
printf '[%s]' "$(printf '%s\n' "${x/$p/}" "${@:1:2}" d/${u:-*}.*)" ${a[*]^^[ab]} "$((${u:-3}))" > >(cat)
