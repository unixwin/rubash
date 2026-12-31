x=''
n=5
shopt -s dotglob
g='?'
for i in "${w:=${x: $((n + 1)):2}}" $((1 % 3)) d/$(printf %s "$g").?xt; do printf '<%s>\n' "$i"; done
