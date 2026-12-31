shopt -s globstar
g='*'
printf '%s:' ad/**/${u:-[ab]?}.txt_ d/$(printf %s "$g").* $(($(printf %s $(((4?${u:-1}:${u:-5}) % 3))) * 2)) >&2
