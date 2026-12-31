slice() { printf '[%s]' "$@"; printf ' i=%s\n' "$i"; }
a=(5 8 13 21 34)
i=1
slice "${a[@]:i++:i}" "$((i--))"
