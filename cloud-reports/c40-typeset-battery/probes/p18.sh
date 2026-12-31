# Print indexed values with holes and embedded newlines
declare -a board=([3]=$'A\nB' [1]='' [8]='* ?')
declare -p board
