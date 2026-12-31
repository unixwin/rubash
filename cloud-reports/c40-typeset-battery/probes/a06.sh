# Append text at index zero of a sparse array
declare -a queue=([5]=tail)
queue+=head
declare -p queue
