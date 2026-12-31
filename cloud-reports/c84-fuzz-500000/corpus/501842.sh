g='[ab]?'
a=(A 'b c' a)
set -- L$(cat <(printf '[%s]' d/$(printf %s "$g").* "${a[@]/%a/}") <(printf '%s\n' d/$g.* ${a[@]/%[ab]/<&>})):$# d/$(printf %s "$g").?xt
printf '%s\n' "$#" "$@"
