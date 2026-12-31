# Index backward over a hole and overwrite the last element
typeset -a rail=([2]=a [5]=b)
echo "${rail[-2]-gap}:${rail[-4]}"
rail[-1]=c
echo "${rail[5]}"
