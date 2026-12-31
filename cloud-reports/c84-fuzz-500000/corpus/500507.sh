shopt -s nullglob
x='a  B'
r=x
set -- A 'ab c' a
b=($(printf '[%s]' "${u:-d/[ab]?.?xt}" "${!r}" ${x/a/<&>}) "${@:1:2}" d/*/a*)
printf '%s\n' "${#b[@]}" "${b[@]}"
