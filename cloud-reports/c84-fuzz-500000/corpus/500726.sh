a=('a b' '' aba)
n=3
set -- A 'ab c' a
cat <(printf '<%s>\n' pre${a[@]: $((4 * 2)):$((n * 2))}_ "$@")
