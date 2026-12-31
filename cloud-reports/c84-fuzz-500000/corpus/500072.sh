shopt -s dotglob
g='*'
shopt -s nullglob
a=(A 'b c' a)
x='a/a.b'
n=1
cat <(printf '[%s]' "$(cat <(printf '%s:' d/*/$(printf %s "$g")* d/a*$((3 % 2 + 1)).* "${a[@]/[ab]/}"))" "$(($(((1 ^ ${#x}) * 2))))") <(printf '%s\n' "$((((2?${#a[*]}:n) < $((${u:-4} * 2))) * 2))" d/a' '**)
