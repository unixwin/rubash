set -- a bb aba
shopt -s dotglob
g='[!x]*'
x='a:b:c'
p='a*'
for i in pre"$(cat <(printf '%s:' "${#@}" d/[!b]** d/$g))":$# ${x: $((3 * 2)):1} "${x##$p}"; do printf '<%s>\n' "$i"; done
