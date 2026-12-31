g='[ab]?'
shopt -s nullglob
x='a*b?'
p='a'
cat < <(printf '%s\n' a$(printf '%s:' d/$(printf %s "$g").* "$((${u:-5}))")_ d/$g.?xt "${x/%$p/${n:-Z}}")
