shopt -s extglob
: >out.7 >data
printf 'line\n' >out.+([0-9])
read -r first <out.7
printf '<%s>\n' "$first"
