x='a b a'
set -- a bb aba
p='*a'
shopt -s nullglob
g='a*'
printf '<%s>\n' "$(cat <(printf '[%s]' "${x:-${x:+$*}}" "${@//a/B}" "${x/%$p/X}"))" ${@:1:2} d/*/$(printf %s "$g")
