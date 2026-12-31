# Reuse a printed declaration after unsetting the original
declare -au pieces=('oak tree' $'X\nY')
saved=$(declare -p pieces)
unset pieces
eval "$saved"
pieces+=(Bee)
declare -p pieces
