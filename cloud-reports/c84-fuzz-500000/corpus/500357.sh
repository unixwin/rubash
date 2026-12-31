shopt -s nullglob
x='a/a.b'
r=x
n=5
b=(d/*/a*$(($(printf %s $((${#x} * 2))) % 2 + 1)).txt "${!r}")
(( ${#b[@]} > $(((3 + (n ^ 1)) + 1)) ))
