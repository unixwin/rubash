x='a  B'
g='a*'
shopt -s globstar
cat <(cat <(printf '%s\n' "${x:+$(cat <(printf '%s:' d/$(printf %s "$g")* d/**/$g.?xt))}" "$(((3 + ${u:-$((1 * 2))}) + 1))" "${x/%a/}"))
