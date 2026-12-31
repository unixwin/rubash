# Query a subscripted operand instead of the whole array
declare -a pool=([4]=rock)
declare -p 'pool[4]'
