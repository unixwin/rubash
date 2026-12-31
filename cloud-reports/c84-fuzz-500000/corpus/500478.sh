n=5
set -- 'a b' '' ba
x='a/a.b'
a=('a b' '' aba)
for i in "$(printf '%s:' "${w:=$(((n * $((${u:-2} % 3))) + 1))}" "$*" "${x: 1:$(((${u:-4} & 3) * 2))}")" "${a[@]//[ab]/${n:-Z}}"; do printf '<%s>\n' "$i"; done
