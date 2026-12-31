# Fold the final read field including embedded spaces
typeset -u rest
read -r first rest <<< 'a bCd Ef'
echo "$first|$rest"
