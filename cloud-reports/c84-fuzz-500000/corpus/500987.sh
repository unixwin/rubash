shopt -s dotglob
g='a*'
set -- 'a b' '' ba
x='abBA'
cat < <(printf '[%s]' "$(printf '%s\n' "$((4 + 1))" d/$g)" "${@:1:2}" "${x/#a/X}")
