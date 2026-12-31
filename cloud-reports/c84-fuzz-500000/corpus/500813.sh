shopt -s dotglob
g='?'
x='a:b:c'
r=x
cat <(printf '%s:' pre"${v:-$(cat <(printf '%s\n' $((${u:-5} % 3)) d/*/$(printf %s "$g").?xt))}":$# "${!r}")
