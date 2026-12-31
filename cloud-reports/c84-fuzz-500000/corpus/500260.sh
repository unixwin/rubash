shopt -s globstar
x='abBA'
r=x
a=(ba aaa 'x y')
shopt -s nullglob
cat <(printf '[%s]' d/**/${u:-z?} ${!r} $((${#a[@]} - (${#x} ^ ${u:-4})))) <(printf '<%s>\n' "${!r}" d/*/${u:-a' '*}.txt)
