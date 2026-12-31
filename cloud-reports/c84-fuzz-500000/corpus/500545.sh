shopt -s nullglob
n=1
x='a  B'
r=x
a=(A 'b c' a)
shopt -s dotglob
set -- '' 'a*' 'x y'
cat <(printf '<%s>\n' "$(cat <(printf '%s\n' pred/*/a*$(((n < ${u:-4}) % 2 + 1)).txt:$# "$(($(((n?${#x}:n) % 3)) % 3))" ${!r}) <(printf '%s:' $((5 & 3)) ${a[@],,} "${!r}"))" "$(($(printf %s $((${u:-$((n * 2))} * 2))) * 2))") <(printf '[%s]' d/?[12]* "${#@}")
