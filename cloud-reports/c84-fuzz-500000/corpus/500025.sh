set -- 'a b' '' ba
a=('' 'a*' 'a:a')
cat < <(printf '%s\n' "$(cat < <(printf '[%s]' pred/**:$# "${@:1:2}"))" "${a[@]@Q}")
