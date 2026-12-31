# Overwrite a duplicate key during compound initialization
typeset -A stock=([fig]=9 [pear]=4 [fig]=2)
echo "${#stock[@]}:${stock[fig]}"
