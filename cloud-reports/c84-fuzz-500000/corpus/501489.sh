a=('a b' '' aba)
n=2
shopt -s dotglob
g='a?'
set -- "$(cat <(printf '[%s]' "${a[$(((${u:-3} * ${u:-1}) % 3))%3]}" "${a[@]%%*a}" $((n * 2))))" d/$(printf %s "$g")
printf '%s\n' "$#" "$@"
