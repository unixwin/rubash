shopt -s globstar
x='a:b:c'
set -- A 'ab c' a
n=5
a=(A 'b c' a)
p='a?'
cat <(printf '%s\n' d/**/* ${#x} $((${#@} * (0 & n)))) <(printf '%s:' "${a[@]/#$p/X}" "$((n + 1))" $((n % 3)))
