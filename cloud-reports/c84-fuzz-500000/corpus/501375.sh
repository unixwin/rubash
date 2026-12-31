set -- '' 'a*' 'x y'
a=(A 'b c' a)
x='a:b:c'
cat <(printf '[%s]' pre"${@:1:2}":$# ${a[@]//a/X} $((${#x} + ${#@})))
