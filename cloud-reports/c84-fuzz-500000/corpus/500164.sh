a=('' 'a*' 'a:a')
set -- A 'ab c' a
g='?'
shopt -s dotglob
set -- pre$(printf '%s\n' d/*/[ab]$(((${#a[@]} & ${#@}) % 2 + 1)).* d/$(printf %s "$g").txt ${a[1],,})R d/$(printf %s "$g")* "$(($(printf %s $((${u:-2} & 3))) % 3))"
printf '%s\n' "$#" "$@"
