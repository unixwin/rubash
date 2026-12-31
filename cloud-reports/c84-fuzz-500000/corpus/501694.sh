shopt -s dotglob
set -- '' 'a*' 'x y'
n=4
a=(A 'b c' a)
cat < <(printf '[%s]' "$(cat <(printf '[%s]' ad/[ab]$((${#@} % 2 + 1)).*_ "$((((1 - ${u:-2})?${u:-1}:n) * 2))" ${a[@]^a}))" "${a[*]%a*}")
