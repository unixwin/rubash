# Set readonly via a subscripted declaration and write another index
declare -a batch=(p q)
declare -r 'batch[1]'
batch[0]=x
echo "$?"
declare -p batch
