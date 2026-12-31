shopt -s globstar
g='?'
set -- 'a b' '' ba
n=5
a=(ba aaa 'x y')
shopt -s nocaseglob
set -- "$(cat <(cat <(printf '[%s]' "$(printf '[%s]' d/**/$(printf %s "$g")* "$@" $((((n ^ 5) < ${#@}) * 2)))" "${a[@]//a/X}")))" "$((${u:-2} + 1))" d/*/${u:-a' '*}
printf '%s\n' "$#" "$@"
