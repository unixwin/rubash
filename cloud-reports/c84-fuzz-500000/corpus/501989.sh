x='a/a.b'
p='a'
set -- A 'ab c' a
shopt -s dotglob
n=3
cat < <(printf '[%s]' "$(cat <(printf '[%s]' ${x/$p/$((3 * 2))} ${@: -2} "${@: -2}"))" d/${u:-[ab]?} "$(((n != ${u:-$((1 * 2))})))")
