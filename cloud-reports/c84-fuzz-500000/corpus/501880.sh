n=4
set -- 'a b' '' ba
x='a b a'
cat <(printf '<%s>\n' a"$((($(printf %s $((0 % 3))) & (n > ${#@})) & 3))"_ $((0 * 2)) "${@//a/B}") <(printf '<%s>\n' ${x/%a/<&>} d/.*)
