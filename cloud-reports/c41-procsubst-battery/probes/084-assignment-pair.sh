u=<(printf one) v=<(printf two)
echo "$u|$v"
[[ $u != "$v" ]]
