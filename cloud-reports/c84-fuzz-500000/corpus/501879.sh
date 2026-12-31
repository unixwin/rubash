x=''
shopt -s nullglob
g='[!x]*'
n=2
b=("${v:-${x:-$(cat <(printf '%s:' "${x^a}" d/$(printf %s "$g")*))}}" ${#x} "${x//?/X}")
(( ${#b[@]} > $(((n | ${u:-4}))) ))
