# Expand a subscript in an unset operand
typeset -A seat=([N]=up [S]=down)
k=N
unset 'seat[$k]'
echo "${seat[N]-gone}:${seat[S]-gone}"
