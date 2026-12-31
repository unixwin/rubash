a=('a b' '' aba)
shopt -s dotglob
g='[!x]*'
x='a b a'
r=x
set -- A 'ab c' a
b=($(cat <(printf '%s:' a"${a[@]/a/<&>}"R d/$(printf %s "$g").*)) ${!r} $@)
(( ${#b[@]} > $(($((${u:-5})) * 2)) ))
