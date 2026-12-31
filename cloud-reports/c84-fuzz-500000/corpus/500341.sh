shopt -s nullglob
set -- A 'ab c' a
n=2
cat <(printf '[%s]' d/*/a** "${#@}" $(($(printf %s $((n + 1)))))) <(printf '<%s>\n' $@ d/*/${u:-{a,b}*})
